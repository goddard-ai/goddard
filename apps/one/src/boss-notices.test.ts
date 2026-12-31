import { expect, test } from 'bun:test'
import type { Message, TranscriptWindow } from '@waku/client'
import { bossNotices, withBossNotices } from './boss-notices'
import { noticeLayout } from './transcript-notice'
import type { TranscriptRow } from './transcript-rows'

function memory() {
  const values = new Map<string, string>()
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
}
function messages(...ids: string[]) {
  return ids.map(
    (id) =>
      ({
        id,
        role: 'assistant',
        content: id,
        turn_id: null,
        created_at: 1,
        streaming: false,
      }) satisfies Message,
  )
}
function rows(items: Message[]): TranscriptRow[] {
  return items.map((message) => ({
    kind: 'message',
    key: 'message-' + message.id,
    message,
    partial: false,
  }))
}
function page(base: number, ids: string[], total: number) {
  return {
    messageBase: base,
    messageCount: total,
    hasMoreAfter: base + ids.length < total,
    entries: messages(...ids).map((message, index) => ({
      afterMessage: base + index,
      data: { kind: 'message', message },
    })),
  } as TranscriptWindow
}
function contents(list: TranscriptRow[]) {
  return list.map((row) => (row.kind === 'message' ? row.message.content : row.key))
}

test('failures survive reopening and remain in order before later replies without changing daemon data', () => {
  const storage = memory()
  const log = bossNotices('boss', 1)
  log.attach('host', storage)
  const session = { messages: messages('before') }
  log.observe(session)
  log.append('failed once')
  log.append('failed twice')
  expect(session.messages).toHaveLength(1)
  const reopened = bossNotices('boss', 1)
  reopened.attach('host', storage)
  session.messages.push(...messages('later'))
  const original = rows(session.messages)
  const combined = withBossNotices(original, reopened.state.items, session)
  expect(contents(combined)).toEqual(['before', 'failed once', 'failed twice', 'later'])
  expect(original).toHaveLength(2)
  const first = combined[1]!
  expect(first).toMatchObject({
    kind: 'message',
    localAnchor: 'later',
    message: { role: 'system', turn_id: null, streaming: false },
  })
  if (first.kind === 'message') expect(noticeLayout(first.message)?.centered).toBe(true)
})

test('host, session and history generation isolate stored failures', () => {
  const storage = memory()
  const log = bossNotices('boss', 1)
  log.append('before scope resolved')
  log.attach('alpha', storage)
  for (const [scope, id, generation] of [
    ['beta', 'boss', 1],
    ['alpha', 'other', 1],
    ['alpha', 'boss', 2],
  ] as const) {
    const other = bossNotices(id, generation)
    other.attach(scope, storage)
    expect(other.state.items).toEqual([])
  }
  const next = bossNotices('boss', 1)
  next.attach('alpha', storage)
  next.observe(null, page(0, ['a'], 1))
  expect(next.state.items[0]?.after).toBe(1)
})

test('older pages use the absolute end, including hidden messages, and never duplicate at a page boundary', () => {
  const log = bossNotices('boss', 1)
  log.observe(null, page(0, ['a'], 3))
  log.append('failure')
  const render = (base: number, ids: string[], total: number) =>
    contents(withBossNotices(rows(messages(...ids)), log.state.items, null, page(base, ids, total)))
  expect(render(0, ['a'], 3)).toEqual(['a'])
  expect(render(2, ['c'], 3)).toEqual(['c', 'failure'])
  expect(render(1, ['b', 'c'], 4)).toEqual(['b', 'c'])
  expect(render(3, ['d'], 4)).toEqual(['failure', 'd'])
  expect(render(4, ['e'], 5)).toEqual(['e'])
  const window = page(1, ['b', 'hidden', 'd'], 4)
  expect(
    contents(withBossNotices(rows(messages('b', 'd')), log.state.items, null, window)),
  ).toEqual(['b', 'failure', 'd'])
})

test('live tail advances beyond the saved window and unavailable storage leaves the notice readable', () => {
  const log = bossNotices('boss', 0)
  const storage = {
    getItem: () => '{broken',
    setItem: () => {
      throw new Error('no writes')
    },
  }
  log.attach('host', storage)
  const session = { messages: messages('one', 'two') }
  const window = page(5, ['one'], 6)
  log.observe(session, window)
  log.append('failure')
  expect(log.state.items[0]?.after).toBe(7)
  expect(
    contents(withBossNotices(rows(session.messages), log.state.items, session, window)),
  ).toEqual(['one', 'two', 'failure'])
})

test('a delayed write from another window stays beside the message it followed', () => {
  const storage = memory()
  const earlier = bossNotices('boss', 1)
  const later = bossNotices('boss', 1)
  earlier.attach('host', storage)
  later.attach('host', storage)
  const session = { messages: messages('a', 'b') }
  earlier.observe({ messages: messages('a') })
  later.observe(session)
  later.append('second')
  earlier.append('first')
  const reopened = bossNotices('boss', 1)
  reopened.attach('host', storage)
  expect(contents(withBossNotices(rows(session.messages), reopened.state.items, session))).toEqual([
    'a',
    'first',
    'b',
    'second',
  ])
})

test('spoken activity keeps the receiving task, turn and absolute message boundary on reload', () => {
  const storage = memory()
  const notices = bossNotices('task', 1)
  notices.attach('host', storage)
  notices.observe(null, page(4, ['before'], 5))
  notices.spoken('speech-id', ['first', 'second'], 'turn')
  notices.spoken('speech-id', ['duplicate'], null)
  const restored = bossNotices('task', 1)
  restored.attach('host', storage)
  const items = messages('before', 'after')
  expect(
    withBossNotices(rows(items), restored.state.items, null, page(4, ['before', 'after'], 6))[1],
  ).toMatchObject({
    kind: 'activity-group',
    turnId: 'turn',
    localAnchor: 'after',
    items: [
      { activity: { title: 'Spoken aloud', detail: 'first second', kind: 'tool', complete: true } },
    ],
  })
  expect(restored.state.items).toHaveLength(1)
  for (const other of [bossNotices('task', 2), bossNotices('next', 1)]) {
    other.attach('host', storage)
    expect(other.state.items).toEqual([])
  }
})

import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createRushSearch, rushSearchKey, type RushLiveMatch } from './rush-search'
import { transcriptLanding } from './transcript-landing'

test('Rush scopes Find and Escape to the open search before dismissal', () => {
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

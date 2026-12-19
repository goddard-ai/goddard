import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  clearCommitIntent,
  parseCommitIntent,
  readCommitHead,
  saveCommitIntent,
} from './git-commit-journal'

test('commit recovery distinguishes an unborn branch from unavailable history', async () => {
  const client = (response: unknown) => ({ request: async () => response }) as unknown as WakuClient
  expect(
    await readCommitHead(
      client({ type: 'workspace', result: { type: 'commits', entries: [{ sha: 'abc' }] } }),
      '/work',
    ),
  ).toBe('abc')
  expect(
    await readCommitHead(
      client({ type: 'workspace', result: { type: 'commits', entries: [] } }),
      '/work',
    ),
  ).toBeNull()
  expect(await readCommitHead(client({ type: 'ack' }), '/work')).toBeUndefined()
  expect(
    await readCommitHead(
      {
        request: async () => {
          throw new Error('offline')
        },
      } as unknown as WakuClient,
      '/work',
    ),
  ).toBeUndefined()
})

test('recovers a pending commit message without persisting incognito text', () => {
  const data = new Map<string, string>()
  const storage = {
    setItem: (key: string, value: string) => data.set(key, value),
    getItem: (key: string) => data.get(key) ?? null,
  } as Storage
  saveCommitIntent(storage, 'normal', 'Fix the issue', true, false)
  expect(parseCommitIntent(data.get('normal'))).toMatchObject({
    version: 1,
    message: 'Fix the issue',
    includeUnstaged: true,
  })
  saveCommitIntent(storage, 'private', 'private text', false, true)
  expect(data.get('private')).toMatch(/^pending:[a-f0-9-]+$/)
  expect(parseCommitIntent(data.get('private'))).toBeNull()
  data.set('invalid', '{')
  expect(parseCommitIntent(data.get('invalid'))).toBeNull()
  saveCommitIntent(storage, 'with-head', 'message', false, false, '0123456789abcdef')
  expect(parseCommitIntent(data.get('with-head'))?.headBefore).toBe('0123456789abcdef')
  saveCommitIntent(storage, 'first-commit', 'message', true, false, null)
  expect(parseCommitIntent(data.get('first-commit'))?.headBefore).toBeNull()
  data.delete('private')
  saveCommitIntent(storage, 'private', 'private text', false, true, '0123456789abcdef')
  expect(data.get('private')).toMatch(/^pending:[a-f0-9-]+$/)
  saveCommitIntent(storage, 'combined', 'message', true, false, 'abc', true)
  expect(parseCommitIntent(data.get('combined'))?.push).toBe(true)
  data.delete('private')
  saveCommitIntent(storage, 'private', 'private text', true, true, 'abc', true)
  expect(data.get('private')).toMatch(/^pending:[a-f0-9-]+$/)
  data.set('invalid-head', '{"version":1,"message":"m","includeUnstaged":false,"headBefore":42}')
  expect(parseCommitIntent(data.get('invalid-head'))).toBeNull()
})

for (const incognito of [false, true]) {
  test(
    'late acknowledgement cannot clear another identical attempt (private=' + incognito + ')',
    () => {
      const data = new Map<string, string>()
      const storage = {
        setItem: (key: string, value: string) => data.set(key, value),
        getItem: (key: string) => data.get(key) ?? null,
        removeItem: (key: string) => data.delete(key),
      } as Storage
      const save = () =>
        saveCommitIntent(storage, 'checkout', 'message', true, incognito, 'old', true)
      const first = save()
      expect(save).toThrow('already needs review')
      expect(data.get('checkout')).toBe(first)
      expect(clearCommitIntent(storage, 'checkout', first)).toBe(true)
      const second = save()
      expect(second).not.toBe(first)
      expect(clearCommitIntent(storage, 'checkout', first)).toBe(false)
      expect(data.get('checkout')).toBe(second)
      expect(clearCommitIntent(storage, 'checkout', second)).toBe(true)
      expect(data.size).toBe(0)
    },
  )
}

test('legacy and unreadable commit records remain pending until explicitly checked', () => {
  const legacy = '{"version":1,"message":"old","includeUnstaged":true}'
  expect(parseCommitIntent(legacy)?.message).toBe('old')
  expect(parseCommitIntent('pending')).toBeNull()
  for (const raw of [legacy, 'pending', '{']) {
    let entry: string | null = raw
    const storage = {
      getItem: () => entry,
      removeItem: () => {
        entry = null
      },
    } as Storage
    expect(() => saveCommitIntent(storage, 'key', 'new', false, false)).toThrow(
      'already needs review',
    )
    expect(clearCommitIntent(storage, 'key', raw)).toBe(true)
    expect(entry).toBeNull()
  }
})

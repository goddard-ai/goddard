import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { readCommitHead, readCommitIntent, saveCommitIntent } from './git-commit-journal'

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
  expect(readCommitIntent(storage, 'normal')).toEqual({
    version: 1,
    message: 'Fix the issue',
    includeUnstaged: true,
  })
  saveCommitIntent(storage, 'private', 'private text', false, true)
  expect(data.get('private')).toBe('pending')
  expect(readCommitIntent(storage, 'private')).toBeNull()
  data.set('invalid', '{')
  expect(readCommitIntent(storage, 'invalid')).toBeNull()
  saveCommitIntent(storage, 'with-head', 'message', false, false, '0123456789abcdef')
  expect(readCommitIntent(storage, 'with-head')?.headBefore).toBe('0123456789abcdef')
  saveCommitIntent(storage, 'first-commit', 'message', true, false, null)
  expect(readCommitIntent(storage, 'first-commit')?.headBefore).toBeNull()
  saveCommitIntent(storage, 'private', 'private text', false, true, '0123456789abcdef')
  expect(data.get('private')).toBe('pending')
  saveCommitIntent(storage, 'combined', 'message', true, false, 'abc', true)
  expect(readCommitIntent(storage, 'combined')?.push).toBe(true)
  saveCommitIntent(storage, 'private', 'private text', true, true, 'abc', true)
  expect(data.get('private')).toBe('pending')
  data.set('invalid-head', '{"version":1,"message":"m","includeUnstaged":false,"headBefore":42}')
  expect(readCommitIntent(storage, 'invalid-head')).toBeNull()
})

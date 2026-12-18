import { expect, test } from 'bun:test'
import { readCommitIntent, saveCommitIntent } from './git-commit-journal'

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
})

import { expect, test } from 'bun:test'
import { beginGitOperation } from './git-operation'
import type { WakuClient } from '@waku/client'
import {
  acknowledgeCommit,
  commitBranchWarning,
  readPendingCommit,
  clearCommitIntent,
  parseCommitIntent,
  readCommitHead,
  recoverCommitDraft,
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

test('a recovered subject follows the reviewed parent, including a confirmed first commit', () => {
  const task = { id: 'owner', incognito: false }
  const intent = {
    version: 1 as const,
    taskId: task.id,
    message: 'Initial work',
    includeUnstaged: false,
    headBefore: null,
  }
  expect(recoverCommitDraft(intent, task, null)).toEqual({ message: 'Initial work', include: false })
  expect(recoverCommitDraft(intent, task, 'new').message).toBe('')
  expect(recoverCommitDraft(intent, task, undefined).message).toBe('')
  expect(recoverCommitDraft({ ...intent, headBefore: undefined }, task, undefined).message).toBe('')
  for (const other of [null, { ...task, id: 'other' }, { ...task, incognito: true }]) {
    expect(recoverCommitDraft(intent, other, null)).toEqual({ message: '', include: true })
  }
  expect(recoverCommitDraft({ ...intent, taskId: undefined }, task, null).message).toBe('')
})

test('branch-bound draft recovery requires the reviewed branch even before the first commit', () => {
  const task = { id: 'owner', incognito: false }
  const intent = {
    version: 1 as const,
    taskId: task.id,
    message: 'Initial work',
    includeUnstaged: true,
    headBefore: null,
    branchBefore: 'work',
  }
  expect(recoverCommitDraft(intent, task, null, 'work').message).toBe('Initial work')
  for (const branch of [undefined, 'other'])
    expect(recoverCommitDraft(intent, task, null, branch)).toEqual({ message: '', include: false })
  expect(commitBranchWarning(intent, 'work')).toBeUndefined()
  expect(commitBranchWarning(intent, 'other')).toContain('work')
  expect(commitBranchWarning(intent, 'other')).toContain('other')
  for (const branchBefore of ['', null, 42])
    expect(parseCommitIntent(JSON.stringify({ ...intent, branchBefore }), task.id)).toBeNull()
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
  saveCommitIntent(storage, 'private', 'private text', true, true, 'abc', true, 'task', 'secret')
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
  expect(parseCommitIntent(legacy, 'task')).toBeNull()
  expect(parseCommitIntent(JSON.stringify({ ...JSON.parse(legacy), taskId: '' }), '')).toBeNull()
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

test('manual recovery waits for the checkout and only acknowledges the reviewed attempt', () => {
  const checkout = 'remote/task'
  const key = 'goddard.one.pending-commit:' + checkout
  let saved: string | null = 'pending:first'
  let readable = true
  let writable = true
  let ignoreRemoval = false
  const storage = {
    getItem(name: string) {
      if (!readable) throw new Error('unavailable')
      return name === key ? saved : null
    },
    removeItem(name: string) {
      if (!writable) throw new Error('unavailable')
      if (name === key && !ignoreRemoval) saved = null
    },
  } as Storage
  const acknowledge = (expected: string | undefined, current = true) =>
    acknowledgeCommit(checkout, expected, () => current, storage)
  const finish = beginGitOperation(checkout)!
  try {
    expect(acknowledge('pending:first').error).toContain('Wait')
    expect(saved).toBe('pending:first')
  } finally {
    finish()
  }
  expect(acknowledge('pending:first', false).error).toContain('checkout changed')
  expect(saved).toBe('pending:first')
  saved = 'pending:second'
  expect(acknowledge('pending:first').receipt).toBe('pending:second')
  expect(saved).toBe('pending:second')
  readable = false
  expect(readPendingCommit(key, storage)).toBeUndefined()
  expect(acknowledge('pending:second').receipt).toBeUndefined()
  readable = true
  expect(acknowledge(undefined).error).toContain('changed')
  writable = false
  expect(acknowledge('pending:second').error).toContain('Could not update')
  expect(saved).toBe('pending:second')
  writable = true
  ignoreRemoval = true
  expect(acknowledge('pending:second').receipt).toBe('pending:second')
  ignoreRemoval = false
  expect(acknowledge('pending:second')).toEqual({ receipt: null, error: null })
  expect(saved).toBeNull()
})

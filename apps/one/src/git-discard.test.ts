import { expect, test } from 'bun:test'
import type { GitPanelSnapshot, WakuClient } from '@waku/client'
import { discardGitFile, gitDiscardTarget } from './git-discard'

test('discard rechecks the checkout and identifies staged new files as deletions', async () => {
  const file = { path: 'new.txt', status: 'A', additions: 1, deletions: 0, untracked: false }
  const snapshot = {
    branch: 'feature',
    staged: [file],
    unstaged: [],
  } as unknown as GitPanelSnapshot
  const target = gitDiscardTarget(snapshot, file.path)!
  expect(target.deletesFile).toBe(true)
  const calls: string[] = []
  let current = snapshot
  const client = {
    request: async ({ operation }: { operation: { type: string } }) => {
      calls.push(operation.type)
      return operation.type === 'inspectGitPanel'
        ? { type: 'workspace', result: { type: 'gitPanel', snapshot: current } }
        : { type: 'workspace', result: { type: 'ack' } }
    },
  } as unknown as WakuClient
  current = { ...snapshot, branch: 'other' }
  await expect(discardGitFile(client, '/repo', null, target, () => true)).rejects.toThrow('changed')
  expect(calls).toEqual(['inspectGitPanel'])
  current = snapshot
  await expect(discardGitFile(client, '/repo', null, target, () => false)).rejects.toThrow(
    'changed',
  )
  await discardGitFile(client, '/repo', null, target, () => true)
  expect(calls).toEqual(['inspectGitPanel', 'inspectGitPanel', 'inspectGitPanel', 'discardFile'])
})

test('discard describes tracked and untracked paths and never retries a lost reply', async () => {
  const tracked = { path: 'tracked', status: 'M', additions: 1, deletions: 1, untracked: false }
  const untracked = { path: 'folder/', status: '??', additions: 0, deletions: 0, untracked: true }
  const snapshot = {
    branch: 'feature',
    staged: [],
    unstaged: [tracked, untracked],
  } as unknown as GitPanelSnapshot
  expect(gitDiscardTarget(snapshot, 'tracked')?.deletesFile).toBe(false)
  expect(gitDiscardTarget(snapshot, 'folder/')?.deletesFile).toBe(true)
  expect(gitDiscardTarget(snapshot, 'missing')).toBeNull()
  const calls: string[] = []
  const client = {
    request: async ({ operation }: { operation: { type: string } }) => {
      calls.push(operation.type)
      if (operation.type === 'discardFile') throw new Error('connection lost')
      return { type: 'workspace', result: { type: 'gitPanel', snapshot } }
    },
  } as unknown as WakuClient
  await expect(
    discardGitFile(client, '/repo', null, gitDiscardTarget(snapshot, 'tracked')!, () => true),
  ).rejects.toThrow('Check the file before trying again')
  expect(calls).toEqual(['inspectGitPanel', 'discardFile'])
})

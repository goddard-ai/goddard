import { expect, test } from 'bun:test'
import type { GitPanelSnapshot, WakuClient } from '@waku/client'
import { discardGitFile, gitDiscardTarget, prepareDiscard } from './git-discard'

function diff(staged: boolean, patch = 'original') {
  return {
    type: 'workspace',
    result: {
      type: 'reviewDiff',
      data: {
        source: staged ? 'staged' : 'unstaged',
        patch,
        numstat: '1 1',
        completeContext: true,
      },
    },
  }
}

test('discard rechecks the checkout and identifies staged new files as deletions', async () => {
  const file = { path: 'new.txt', status: 'A', additions: 1, deletions: 0, untracked: false }
  const snapshot = {
    branch: 'feature',
    staged: [file],
    unstaged: [],
  } as unknown as GitPanelSnapshot
  expect(gitDiscardTarget(snapshot, file.path)?.deletesFile).toBe(true)
  const calls: string[] = []
  let current = snapshot
  const client = {
    request: async ({ operation }: { operation: { type: string } }) => {
      calls.push(operation.type)
      if (operation.type === 'fileDiff') return diff(true)
      return operation.type === 'inspectGitPanel'
        ? { type: 'workspace', result: { type: 'gitPanel', snapshot: current } }
        : { type: 'workspace', result: { type: 'ack' } }
    },
  } as unknown as WakuClient
  const target = await prepareDiscard(client, '/repo', snapshot, file.path)
  current = { ...snapshot, branch: 'other' }
  await expect(discardGitFile(client, '/repo', null, target, () => true)).rejects.toThrow('changed')
  expect(calls).toEqual(['fileDiff', 'inspectGitPanel'])
  current = snapshot
  await expect(discardGitFile(client, '/repo', null, target, () => false)).rejects.toThrow(
    'changed',
  )
  await discardGitFile(client, '/repo', null, target, () => true)
  expect(calls).toEqual([
    'fileDiff',
    'inspectGitPanel',
    'inspectGitPanel',
    'fileDiff',
    'inspectGitPanel',
    'discardFile',
  ])
})

test('discard refuses a changed HEAD on the same branch before dispatch', async () => {
  const file = { path: 'file', status: 'M', additions: 1, deletions: 1, untracked: false }
  const snapshot = {
    branch: 'feature',
    head: 'first',
    staged: [],
    unstaged: [file],
  } as unknown as GitPanelSnapshot
  let current = snapshot
  let discarded = 0
  const client = {
    async request({ operation }: { operation: { type: string } }) {
      if (operation.type === 'fileDiff') return diff(false)
      if (operation.type === 'inspectGitPanel')
        return { type: 'workspace', result: { type: 'gitPanel', snapshot: current } }
      if (operation.type === 'discardFile') discarded++
      return { type: 'workspace', result: { type: 'ack' } }
    },
  } as unknown as WakuClient
  const target = await prepareDiscard(client, '/repo', snapshot, file.path)
  current = { ...snapshot, head: 'second' }
  await expect(discardGitFile(client, '/repo', null, target, () => true)).rejects.toThrow('changed')
  expect(discarded).toBe(0)

  const unborn = { ...snapshot, head: undefined }
  const beforeFirstCommit = await prepareDiscard(client, '/repo', unborn, file.path)
  current = snapshot
  await expect(
    discardGitFile(client, '/repo', null, beforeFirstCommit, () => true),
  ).rejects.toThrow('changed')
  expect(discarded).toBe(0)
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
      if (operation.type === 'fileDiff') return diff(false)
      if (operation.type === 'discardFile') throw new Error('connection lost')
      return { type: 'workspace', result: { type: 'gitPanel', snapshot } }
    },
  } as unknown as WakuClient
  await expect(
    discardGitFile(
      client,
      '/repo',
      null,
      await prepareDiscard(client, '/repo', snapshot, 'tracked'),
      () => true,
    ),
  ).rejects.toThrow('Check the file before trying again')
  expect(calls).toEqual(['fileDiff', 'inspectGitPanel', 'fileDiff', 'inspectGitPanel', 'discardFile'])
})

test('same line counts cannot authorize discarding a changed index or worktree patch', async () => {
  for (const scenario of ['index', 'working', 'host', 'unavailable', 'disconnected', 'unchanged']) {
    const file = { path: 'both', status: 'M', additions: 1, deletions: 1, untracked: false }
    const snapshot = {
      branch: 'feature',
      staged: [file],
      unstaged: [file],
    } as unknown as GitPanelSnapshot
    let confirming = false
    let active = true
    let discarded = 0
    const client = {
      async request({ operation }: any) {
        if (operation.type === 'inspectGitPanel')
          return { type: 'workspace', result: { type: 'gitPanel', snapshot } }
        if (operation.type === 'fileDiff') {
          expect(operation.path).toBe('both')
          if (confirming && scenario === 'unavailable') throw new Error('failed to read')
          if (confirming && scenario === 'disconnected') active = false
          const changed = confirming && scenario === (operation.staged ? 'index' : 'working')
          return diff(operation.staged, changed ? 'new edit' : 'original')
        }
        if (operation.type === 'discardFile') discarded++
        return { type: 'workspace', result: { type: 'ack' } }
      },
    } as unknown as WakuClient
    const target = await prepareDiscard(client, '/repo', snapshot, file.path)
    confirming = true
    const run = discardGitFile(
      scenario === 'host' ? ({ ...client } as WakuClient) : client,
      '/repo',
      null,
      target,
      () => active,
    )
    if (scenario === 'unchanged') await run
    else await expect(run).rejects.toThrow()
    expect(discarded).toBe(scenario === 'unchanged' ? 1 : 0)
  }
})

test('discard stops if a staged file gains a working edit or changes checkout during patch reads', async () => {
  const file = { path: 'one', status: 'M', additions: 1, deletions: 1, untracked: false }
  const snapshot = {
    branch: 'feature', head: 'first', staged: [file], unstaged: [],
  } as unknown as GitPanelSnapshot
  for (const change of ['working', 'head', 'root', 'disconnect', 'unrelated']) {
    let current = snapshot
    let active = true
    let sameRoot = true
    let confirming = false
    let discarded = 0
    const client = {
      async request({ operation }: any) {
        if (operation.type === 'inspectGitPanel')
          return { type: 'workspace', result: { type: 'gitPanel', snapshot: current } }
        if (operation.type === 'fileDiff') {
          if (confirming) {
            if (change === 'working') current = { ...snapshot, unstaged: [file] }
            if (change === 'unrelated') current = { ...snapshot, unstaged: [{ ...file, path: 'two' }] }
            if (change === 'head') current = { ...snapshot, head: 'second' }
            if (change === 'root') sameRoot = false
          }
          return diff(true)
        }
        if (operation.type === 'discardFile') discarded++
        return { type: 'workspace', result: { type: 'ack' } }
      },
    } as unknown as WakuClient
    const target = await prepareDiscard(client, '/repo', snapshot, file.path)
    confirming = true
    const result = discardGitFile(client, '/repo', null, target, () => active, async () => {
      if (change === 'disconnect') active = false
      return sameRoot
    })
    if (change === 'unrelated') await result
    else await expect(result).rejects.toThrow('changed')
    expect(discarded).toBe(change === 'unrelated' ? 1 : 0)
  }
})

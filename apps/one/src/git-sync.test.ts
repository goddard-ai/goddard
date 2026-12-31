import { expect, test } from 'bun:test'
import type { GitPanelSnapshot, WakuClient } from '@waku/client'
import { resolutionDraftText, runGitSync, syncDetails, replaceSyncRecord, syncResolutionPrompt } from './git-sync'

function fixture() {
  const reviewed = {
    branch: 'topic',
    origin_url: 'not-for-storage',
    upstream: { name: 'origin/topic', behind: 2, ahead: 1 },
  } as GitPanelSnapshot
  const state = {
    raw: null as string | null,
    snapshot: reviewed,
    active: true,
    detached: true,
    head: 'abc',
    abortAck: true,
    afterAbort: () => {},
    afterPull: () => {},
    afterInspect: () => {},
    conflict: 'rebase' as string | null,
  }
  const calls: string[] = []
  const storage = {
    getItem: () => state.raw,
    setItem: (_: string, value: string) => {
      state.raw = value
    },
    removeItem: () => {
      state.raw = null
    },
  } as Storage
  const client = {
    connected: true,
    async request({ operation }: any) {
      expect(operation.cwd).toBe('/linked')
      calls.push(operation.strategy ?? operation.type)
      const reply = (result: unknown) => ({ type: 'workspace', result })
      switch (operation.type) {
        case 'inspectGitPanel':
          return reply({ type: 'gitPanel', snapshot: state.snapshot })
        case 'inspectBranchMetadata':
          state.afterInspect()
          return reply({
            type: 'branchMetadata',
            snapshot: state.detached
              ? { current: null, detached_head: state.head }
              : { current: 'other', detached_head: null },
          })
        case 'abortSync':
          state.afterAbort()
          return reply({ type: state.abortAck ? 'ack' : 'unknown' })
        case 'pullUpstream':
          state.afterPull()
          return reply({
            type: 'pull',
            outcome: state.conflict
              ? { conflict: { in_progress: state.conflict, files: ['a.ts'] } }
              : 'clean',
          })
      }
    },
  } as unknown as WakuClient
  const run = (kind: 'sync' | 'abort' | 'merge', canInspectConflict?: () => boolean) =>
    runGitSync(
      client,
      '/linked',
      'main',
      kind === 'sync' ? { kind, reviewed } : { kind, record: state.raw! },
      storage,
      'key',
      () => state.active,
      { canInspectConflict },
    )
  return { state, calls, run, storage }
}

test('a stopped rebase can be retried as a merge after reopening the conflict', async () => {
  const { state, calls, run } = fixture()
  await run('sync')
  expect(syncDetails(state.raw)).toEqual({
    canMerge: true,
    conflict: { in_progress: 'rebase', files: ['a.ts'] },
    detail: 'Conflict during rebase: a.ts',
  })
  expect(state.raw).not.toContain('not-for-storage')
  state.conflict = null
  expect(await run('merge')).toBe('Sync completed.')
  expect(calls).toEqual([
    'inspectGitPanel',
    'rebase',
    'inspectBranchMetadata',
    'inspectBranchMetadata',
    'abortSync',
    'inspectGitPanel',
    'merge',
  ])
  expect(state.raw).toBeNull()
})
test('a merge conflict offers resolution without a second merge retry', async () => {
  const { state, run } = fixture()
  await run('sync')
  state.conflict = 'merge'
  await run('merge')
  expect(syncDetails(state.raw)).toEqual({
    canMerge: false,
    conflict: { in_progress: 'merge', files: ['a.ts'] },
    detail: 'Conflict during merge: a.ts',
  })
  await expect(run('merge')).rejects.toThrow('stopped rebase')
})
test('never abort a different checked out branch or retry a legacy conflict without a target', async () => {
  const { state, calls, run } = fixture()
  await run('sync')
  state.detached = false
  await expect(run('merge')).rejects.toThrow('no longer matches')
  state.raw = 'Conflict during rebase: old'
  expect(syncDetails(state.raw)?.canMerge).toBe(false)
  await expect(run('merge')).rejects.toThrow('stopped rebase')
  expect(calls).not.toContain('abortSync')
})
test('abort failure, changed selection or changed upstream prevent the second pull', async () => {
  for (const mode of ['abort', 'selection', 'branch', 'upstream', 'journal']) {
    const { state, calls, run } = fixture()
    await run('sync')
    state.afterAbort = () => {
      if (mode === 'abort') state.abortAck = false
      if (mode === 'selection') state.active = false
      if (mode === 'branch') state.snapshot = { ...state.snapshot, branch: 'other' }
      if (mode === 'upstream') state.snapshot = { ...state.snapshot, upstream: null }
      if (mode === 'journal') state.raw = 'newer'
    }
    await expect(run('merge')).rejects.toThrow()
    expect(calls).not.toContain('merge')
    if (mode === 'journal') expect(state.raw).toBe('newer')
    if (mode === 'abort') expect(syncDetails(state.raw)?.canMerge).toBe(false)
    if (mode === 'selection' || mode === 'branch' || mode === 'upstream')
      expect(state.raw).toBeNull()
  }
})
test('stale dismissal cannot clear newer recovery state and abort alone never pulls', async () => {
  const { state, storage, run, calls } = fixture()
  await run('sync')
  expect(() => replaceSyncRecord(storage, 'key', 'pending', null)).toThrow('changed')
  expect(await run('abort')).toBe('Sync aborted.')
  expect(state.raw).toBeNull()
  expect(calls.at(-1)).toBe('abortSync')
})

test('a different detached HEAD never receives the previous rebase abort', async () => {
  const { state, calls, run } = fixture()
  await run('sync')
  state.head = 'def'
  await expect(run('merge')).rejects.toThrow('no longer matches')
  await expect(run('abort')).rejects.toThrow('no longer matches')
  expect(calls).not.toContain('abortSync')
})

test('resolution prompts distinguish the recorded merge or rebase and its target', async () => {
  const { state, run } = fixture()
  await run('sync')
  expect(syncResolutionPrompt(state.raw)).toContain('`git pull --rebase`')
  state.conflict = 'merge'
  await run('merge')
  expect(syncResolutionPrompt(state.raw)).toContain('`git pull` merge')
  const change = {
    attempt: 'a',
    target: { branch: 'topic', taskId: 'task', original: 'main', destination: 'release' },
  }
  expect(syncResolutionPrompt(JSON.stringify({
    ...change, conflict: { in_progress: 'rebase', files: ['a.ts'] },
  }))).toContain('onto `release` stopped on conflicts')
  expect(syncResolutionPrompt(JSON.stringify({
    ...change, conflict: { in_progress: 'rebase', files: ['a.ts'] },
  }))).toContain('`git rebase --continue`')
  expect(syncResolutionPrompt(JSON.stringify({
    ...change, conflict: { in_progress: 'merge', files: ['a.ts'] },
  }))).toContain('merge of `release`')
  expect(syncResolutionPrompt(JSON.stringify(change))).toBeNull()
  expect(syncResolutionPrompt('Conflict during merge: legacy.ts')).toContain('`git pull` merge')
})

test('closing the panel still records the stopped rebase but cannot authorize another mutation', async () => {
  const { run, calls, state } = fixture()
  state.afterPull = () => { state.active = false }
  await run('sync', () => true)
  expect(syncDetails(state.raw)?.canMerge).toBe(true)
  await expect(run('merge', () => true)).rejects.toThrow('selected checkout')
  expect(calls).toEqual(['inspectGitPanel', 'rebase', 'inspectBranchMetadata'])
  state.active = true
  state.conflict = null
  expect(await run('merge')).toBe('Sync completed.')
})

test('late conflict inspection cannot attach a stopped HEAD after reconnect or journal replacement', async () => {
  for (const mode of ['before', 'during', 'replacement']) {
    const { run, calls, state } = fixture()
    let connected = mode !== 'before'
    state.afterPull = () => { state.active = false }
    state.afterInspect = () => {
      if (mode === 'replacement') state.raw = 'newer'
      else connected = false
    }
    await run('sync', () => connected)
    if (mode === 'before') expect(calls).not.toContain('inspectBranchMetadata')
    if (mode === 'replacement') expect(state.raw).toBe('newer')
    expect(syncDetails(state.raw)?.canMerge).toBe(false)
    expect(calls).not.toContain('abortSync')
  }
})

test('retrying a failed conflict draft preserves the existing text and inserts the prompt once', () => {
  const prompt = syncResolutionPrompt('Conflict during merge: fixture')!
  const existing = 'Please preserve these notes.\n'
  const text = resolutionDraftText(existing, prompt)
  expect(text).toBe(existing + '\n\n' + prompt)
  expect(resolutionDraftText(text, prompt)).toBe(text)
  expect(resolutionDraftText(prompt, prompt)).toBe(prompt)
})

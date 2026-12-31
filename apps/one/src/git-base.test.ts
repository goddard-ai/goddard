import { test, expect } from 'bun:test'
import { paletteGit } from './palette-git'
import { pendingGitOperation } from './git-operation'
import { preparePickerResolution, type SyncResolution } from './palette-sync'
import type { AgentSession, WakuClient } from '@waku/client'
import { baseChoices, hasTaskStarted } from './git-base'
import { resolveSyncInChat, runGitSync, syncDetails } from './git-sync'

function fixture(destination = 'dev') {
  const target = { taskId: 'a', branch: 'topic', original: 'main', destination }
  const task = {
    id: 'a',
    status: 'idle',
    metadata_revision: 7,
    detail_loaded: false,
    turns: [],
    messages: [],
    workspace: { kind: 'worktree', path: '/wt', branch: 'topic', baseBranch: 'main' },
  }
  const sessions = [
    task,
    { ...task, id: 'b' },
    { ...task, id: 'c', workspace: { ...task.workspace, path: '/other' } },
  ]
  let raw: string | null = null
  const storage = {
    getItem: () => raw,
    setItem: (_: string, value: string) => {
      raw = value
    },
    removeItem: () => {
      raw = null
    },
  } as Storage
  let stopped = false
  const operations: any[] = []
  const edits: any[] = []
  const state = {
    dirty: false, conflict: false, blocked: false, head: 'abc', branch: 'topic',
    active: true, leaveAfterRebase: false,
  }
  const client = {
    connected: true,
    subscribeConnectionState() { return () => {} },
    async request({ type, intent, operation }: any) {
      if (type === 'loadTaskState') return { type: 'taskState', sessions }
      if (type === 'applySidebarIntent') {
        edits.push(intent)
        if (state.blocked) return { type: 'sidebarIntent', result: { type: 'blocked' } }
        return {
          type: 'sidebarIntent',
          result: {
            type: 'task',
            session: { id: intent.edit.id, workspace: intent.edit.edit.workspace },
          },
        }
      }
      const reply = (result: unknown) => ({ type: 'workspace', result })
      switch (operation.type) {
        case 'listCommits':
          return reply({ type: 'commits', entries: [{ sha: state.head }] })
        case 'inspectBranchMetadata':
          return reply({
            type: 'branchMetadata',
            snapshot: operation.identity_only
              ? stopped
                ? { current: null, detached_head: 'abc' }
                : { current: state.branch, detached_head: null }
              : {
                  current: 'topic',
                  branches: ['main', 'topic', 'old', 'dev'].map((name, last_commit_at) => ({
                    name,
                    last_commit_at,
                  })),
                },
          })
        case 'inspectCheckoutStatus':
          return reply({ type: 'checkoutStatus', status: { uncommitted_changes: state.dirty } })
        case 'inspectGitPanel':
          return reply({ type: 'gitPanel', snapshot: { branch: 'topic', upstream: null } })
        case 'abortSync':
          stopped = false
          operations.push(operation)
          return reply({ type: 'ack' })
        case 'rebaseOnto':
          stopped = state.conflict
          operations.push(operation)
          if (state.leaveAfterRebase) state.active = false
          return reply({
            type: 'rebase',
            outcome: state.conflict
              ? { conflict: { base: operation.base, files: ['a'], in_progress: 'rebase' } }
              : { rebased: { base: operation.base } },
          })
        default:
          throw new Error(operation.type)
      }
    },
  } as unknown as WakuClient
  const run = (retry = false, locale: 'en' | 'ja' | 'zh-CN' = 'en') =>
    runGitSync(
      client,
      '/wt',
      'main',
      retry ? { kind: 'merge', record: raw! } : { kind: 'base', target },
      storage,
      'key',
      () => state.active,
      { locale },
    )
  const recover = (kind: 'save' | 'abort') =>
    runGitSync(client, '/wt', 'main', { kind, record: raw! }, storage, 'key', () => true)
  const resolve = (prepare: (prompt: string) => Promise<void>) =>
    resolveSyncInChat(client, '/wt', storage, 'key', raw!, () => state.active, prepare)
  return { run, recover, resolve, client, operations, edits, state, task, record: () => raw }
}

test('rebase notices use the selected language and preserve branch names', async () => {
  const f = fixture('main')
  f.state.dirty = true
  await expect(f.run(false, 'ja')).rejects.toThrow('このワークツリーには未コミットの変更があります')
  expect(f.operations).toHaveLength(0)
  f.state.dirty = false
  expect(await f.run(false, 'ja')).toBe('main にリベースしました')
  expect(await fixture().run(false, 'zh-CN')).toBe('已变基到 dev')
})

test('picker pins the recorded base, excludes checkout and ranks by commit time', async () => {
  expect(await baseChoices(fixture().client, '/wt', 'main')).toEqual({
    branch: 'topic',
    names: ['main', 'dev', 'old'],
  })
})
test('base change without upstream survives conflict and retries the selected local branch', async () => {
  const f = fixture()
  f.state.conflict = true
  expect(await f.run()).toBeNull()
  expect(f.edits).toHaveLength(0)
  expect(syncDetails(f.record())).toMatchObject({ canMerge: true, destination: 'dev' })
  f.state.conflict = false
  expect(await f.run(true)).toBe('Rebased onto dev')
  expect(f.operations).toEqual([
    { type: 'rebaseOnto', cwd: '/wt', base: 'dev', onto: 'main', strategy: 'rebase' },
    { type: 'abortSync', cwd: '/wt' },
    { type: 'rebaseOnto', cwd: '/wt', base: 'dev', onto: null, strategy: 'merge' },
  ])
  expect(f.edits.map((intent) => intent.edit.id)).toEqual(['a', 'b'])
  expect(f.edits[0]).toMatchObject({
    expected_revision: 7,
    expected: { edit: { workspace: { baseBranch: 'main' } } },
    edit: { edit: { workspace: { baseBranch: 'dev', branch: 'topic' } } },
  })
  expect(f.record()).toBeNull()
})
test('task becoming busy before selection prevents Git writes', async () => {
  const f = fixture()
  f.task.status = 'working'
  await expect(f.run()).rejects.toThrow('worktree task changed')
  expect(f.operations).toHaveLength(0)
  expect(f.record()).toBeNull()
})
test('metadata rejection after Git succeeds keeps a warning without offering another merge', async () => {
  const f = fixture()
  f.state.blocked = true
  await expect(f.run()).rejects.toThrow('Git completed')
  expect(syncDetails(f.record())?.canMerge).toBe(false)
  await expect(f.run(true)).rejects.toThrow('stopped rebase')
  expect(f.operations).toHaveLength(1)
})

test('leaving the checkout after the rebase keeps the receipt without writing metadata', async () => {
  const f = fixture()
  f.state.leaveAfterRebase = true
  await expect(f.run()).rejects.toThrow('Git completed')
  expect(f.edits).toHaveLength(0)
  expect(syncDetails(f.record())).toMatchObject({ completed: true, canSave: false, canMerge: false })
  await expect(f.recover('abort')).rejects.toThrow('already completed')
  expect(f.operations).toHaveLength(1)
})

test('retry saves only remaining tasks and cannot abort or replay completed Git work', async () => {
  const f = fixture()
  f.state.blocked = true
  await expect(f.run()).rejects.toThrow('Git completed')
  expect(syncDetails(f.record())).toMatchObject({ completed: true, canSave: true })
  await expect(f.recover('abort')).rejects.toThrow('already completed')
  f.state.blocked = false
  f.task.workspace = { ...f.task.workspace, baseBranch: 'dev' }
  f.state.branch = 'another'
  await expect(f.recover('save')).rejects.toThrow('checkout changed')
  f.state.branch = 'topic'
  f.state.head = 'different'
  await expect(f.recover('save')).rejects.toThrow('checkout changed')
  expect(f.edits).toHaveLength(1)
  f.state.head = 'abc'
  expect(await f.recover('save')).toBe('Saved base branch dev')
  expect(f.edits.map((edit) => edit.edit.id)).toEqual(['a', 'b'])
  expect(f.operations).toHaveLength(1)
  expect(f.record()).toBeNull()
})

test('rebase current base checks dirty files before journaling and lets Git find the fork point', async () => {
  const f = fixture('main')
  f.state.dirty = true
  await expect(f.run()).rejects.toThrow('uncommitted changes')
  expect(f.record()).toBeNull()
  expect(f.operations).toHaveLength(0)
  f.state.dirty = false
  expect(await f.run()).toBe('Rebased onto main')
  expect(f.operations).toEqual([
    { type: 'rebaseOnto', cwd: '/wt', base: 'main', onto: null, strategy: 'rebase' },
  ])
  expect(f.edits).toHaveLength(0)
  expect(f.record()).toBeNull()
})
test('retrying a worktree rebase as merge retains its base and leaves task metadata alone', async () => {
  const f = fixture('main')
  f.state.conflict = true
  expect(await f.run()).toBeNull()
  f.state.conflict = false
  expect(await f.run(true)).toBe('Rebased onto main')
  expect(f.operations.at(-1)).toMatchObject({
    type: 'rebaseOnto',
    base: 'main',
    onto: null,
    strategy: 'merge',
  })
  expect(f.edits).toHaveLength(0)
})

test('only a genuinely unstarted task can pick a base by resetting its worktree', () => {
  const draft = { turns: [], messages: [] } as import('@waku/client').AgentSession
  expect(hasTaskStarted(draft)).toBe(false)
  expect(hasTaskStarted({ ...draft, detail_loaded: false })).toBe(true)
  expect(hasTaskStarted({ ...draft, messages: [{ id: 'm' } as typeof draft.messages[number]] })).toBe(true)
})

test('Resolve in chat records the new base for every linked task before drafting', async () => {
  const f = fixture()
  f.state.conflict = true
  await f.run()
  let draft = ''
  await f.resolve(async (prompt) => {
    expect(f.edits.map((intent) => intent.edit.id)).toEqual(['a', 'b'])
    expect(f.edits.map((intent) => intent.edit.edit.workspace.baseBranch)).toEqual(['dev', 'dev'])
    draft = prompt
  })
  expect(draft).toContain('onto `dev`')
  expect(draft).toContain('git rebase --continue')
  expect(f.operations).toHaveLength(1)
  expect(f.record()).toBeNull()
})

test('an interrupted chat handoff can finish without aborting or replaying Git', async () => {
  const f = fixture()
  f.state.conflict = true
  await f.run()
  f.state.blocked = true
  let drafts = 0
  const prepare = async () => { drafts++ }
  await expect(f.resolve(prepare)).rejects.toThrow('save the new worktree base')
  expect(drafts).toBe(0)
  expect(syncDetails(f.record())).toMatchObject({ resolvingBase: true, canMerge: false })
  await expect(f.recover('abort')).rejects.toThrow('Resolve in chat')
  await expect(f.run(true)).rejects.toThrow('Resolve in chat')
  f.state.blocked = false
  f.task.workspace = { ...f.task.workspace, baseBranch: 'dev' }
  await f.resolve(prepare)
  expect(f.edits.map((intent) => intent.edit.id)).toEqual(['a', 'b'])
  expect(drafts).toBe(1)
  expect(f.operations).toHaveLength(1)
})

test('a different checkout cannot inherit a stopped base change or its draft', async () => {
  const f = fixture()
  f.state.conflict = true
  await f.run()
  f.state.active = false
  await expect(f.resolve(async () => { throw new Error('unexpected draft') })).rejects.toThrow('checkout')
  expect(f.edits).toHaveLength(0)
  expect(syncDetails(f.record())?.canMerge).toBe(true)
})


test('palette base conflict hands the checkout lock to resolution once, after the rebase', async () => {
  const f = fixture()
  f.state.conflict = true
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => data.set(key, value),
    removeItem: (key: string) => data.delete(key),
  } as Storage
  const stopped: SyncResolution[] = []
  try {
    Object.defineProperty(globalThis, 'localStorage', { value: storage, configurable: true })
    const palette = () => paletteGit(
      f.task as unknown as AgentSession, f.client, 'local', '/project', () => true,
      () => {}, () => {}, () => {}, undefined, (conflict) => {
        expect(pendingGitOperation(conflict.checkout)).toBeUndefined()
        stopped.push(conflict)
      },
    )
    await palette()!.choose('topic', 'dev')
    expect(stopped).toHaveLength(1)
    expect(stopped[0]).toMatchObject({ baseTaskId: 'a', destination: 'dev', target: { cwd: '/wt' } })
    await palette()!.choose('topic', 'dev')
    expect(stopped).toHaveLength(1)
    await preparePickerResolution(stopped[0]!, storage, async (prompt, current, recheck) => {
      expect(pendingGitOperation(stopped[0]!.checkout)).toBeDefined()
      expect(current()).toBeTrue()
      expect(f.edits.map((intent) => intent.edit.id)).toEqual(['a', 'b'])
      expect(prompt).toContain('onto `dev`')
      await recheck()
    })
    expect(f.operations).toHaveLength(1)
    expect(data.size).toBe(0)
  } finally {
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

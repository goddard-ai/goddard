import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { ambientGitCheckout, paletteGit, paletteGitEntries, paletteGitTargets, runPaletteGit } from './palette-git'
import { pendingGitOperation } from './git-operation'
import { resolveSyncInChat, syncDetails } from './git-sync'

function fixture() {
  const state = { head: 'abc', current: true, raw: null as null | string, reject: false, afterPush: () => {}, inspect: () => {} }
  const calls: any[] = []
  const client = {
    connected: true,
    subscribeConnectionState() { return () => {} },
    async request({ operation }: any) {
      calls.push(operation)
      const reply = (result: unknown) => ({ type: 'workspace', result })
      switch (operation.type) {
        case 'inspectGitPanel':
          state.inspect()
          return reply({
            type: 'gitPanel',
            snapshot: {
              branch: 'topic',
              upstream: { name: 'origin/topic', behind: 0 },
              can_push: true,
              origin_url: 'origin',
            },
          })
        case 'listCommits':
          return reply({ type: 'commits', entries: [{ sha: state.head }] })
        case 'push':
          state.afterPush()
          return reply({ type: 'ack' })
        case 'pullUpstream':
          if (state.reject) throw new Error('Not strictly behind')
          return reply({
            type: 'pull',
            outcome: operation.fast_forward_only
              ? 'clean'
              : { conflict: { in_progress: 'rebase', files: ['file'] } },
          })
        case 'inspectBranchMetadata':
          return reply({
            type: 'branchMetadata',
            snapshot: { current: null, detached_head: state.head },
          })
        default:
          throw new Error(operation.type)
      }
    },
  } as unknown as WakuClient
  const storage = {
    getItem: () => state.raw,
    setItem: (_: string, value: string) => {
      state.raw = value
    },
    removeItem: () => {
      state.raw = null
    },
  } as unknown as Storage
  const run = (action: Parameters<typeof runPaletteGit>[3]) =>
    runPaletteGit(client, '/remote/task', 'main', action, storage, 'key', () => state.current)
  return { run, calls, state, client, storage }
}
test('plain pull delegates fast-forward eligibility to the daemon without a merge fallback', async () => {
  const { run, calls, state } = fixture()
  state.reject = true
  await expect(run('pull')).rejects.toThrow('Not strictly behind')
  expect(calls).toEqual([
    { type: 'pullUpstream', cwd: '/remote/task', strategy: 'merge', fast_forward_only: true },
  ])
  expect(state.raw).toBeNull()
  state.reject = false
  expect(await run('pull')).toBe('Changes pulled')
})
test('pull with rebase can fetch when the locally cached behind count is zero and retains conflict recovery', async () => {
  const { run, calls, state } = fixture()
  expect(await run('pull-rebase')).toBeNull()
  expect(calls.find((c) => c.type === 'pullUpstream')).toEqual({
    type: 'pullUpstream',
    cwd: '/remote/task',
    strategy: 'rebase',
  })
  expect(syncDetails(state.raw)?.canMerge).toBe(true)
  await expect(run('pull')).rejects.toThrow('pending sync changed')
  expect(calls.filter((c) => c.type === 'pullUpstream')).toHaveLength(1)
})
test('push stops on navigation during review and targets the selected daemon checkout on success', async () => {
  const { run, calls, state } = fixture()
  state.inspect = () => {
    state.current = false
  }
  await expect(run('push')).rejects.toThrow('selected checkout')
  expect(calls.map((c) => c.type)).toEqual(['inspectGitPanel'])
  state.current = true
  state.inspect = () => {}
  expect(await run('push')).toBe('Push completed.')
  expect(calls.at(-1)).toEqual({ type: 'push', cwd: '/remote/task' })
})

test('standalone Git follows the invoking split pane and invalidates selection on cd or exit', () => {
  const project = { id: 'p', path: '/project' }
  const panes = ['a', 'b'].map((id) => ({
    id,
    exited: false,
    cwd: '/start',
    shell: { workingDirectory: '/live/' + id },
  }))
  const selected = () => ambientGitCheckout('a', 'b', panes, project)
  const scope = selected()?.scope
  expect(selected()?.cwd).toBe('/live/b')
  expect(selected()?.pane).toBe('b')
  panes[1]!.shell.workingDirectory = '/other'
  expect(selected()?.scope).not.toBe(scope)
  panes[1]!.exited = true
  expect(selected()).toBeNull()
  expect(ambientGitCheckout('missing', null, panes, project)).toBeNull()
  expect(ambientGitCheckout(null, null, panes, project)?.cwd).toBe('/project')
  expect(ambientGitCheckout(null, null, panes)).toBeNull()
})
test('standalone palette exposes only recovery after a stopped pull and leaves task base recovery alone', async () => {
  const { run, state } = fixture()
  await run('pull-rebase')
  expect(paletteGitEntries(state.raw).map((row) => row[0])).toEqual(['merge', 'abort', 'resolved'])
  expect(paletteGitEntries('unknown').map((row) => row[0])).toEqual(['resolved'])
  const record = JSON.parse(state.raw!)
  record.target = { branch: 'topic', taskId: 'task', original: 'main', destination: 'next' }
  expect(paletteGitEntries(JSON.stringify(record))).toEqual([])
})

test('task palette translates pull progress, confirmation and conflict notices', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const { client } = fixture()
  const records = new Map<string, string>()
  const storage = {
    getItem: (key: string) => records.get(key) ?? null,
    setItem: (key: string, value: string) => records.set(key, value),
    removeItem: (key: string) => records.delete(key),
  }
  const notices: string[] = []
  try {
    Object.defineProperty(globalThis, 'localStorage', { value: storage, configurable: true })
    const palette = paletteGit(
      {
        id: 'task', status: 'idle', detail_loaded: false,
        workspace: { kind: 'worktree', path: '/remote/task', baseBranch: 'main' },
      } as AgentSession,
      client, 'east', '/remote', () => true, message => notices.push(message),
      () => {}, () => {}, undefined, undefined, undefined, undefined, 'ja',
    )!
    await palette.run('pull')
    expect(notices).toEqual(['変更を取得中…', '変更を取得しました'])
    await palette.run('pull-rebase')
    expect(notices.at(-1)).toBe('競合のためリベースが停止しました')
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('task pull recovery reopens the same conflict without replaying Git or clearing a replacement', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const { client, calls } = fixture()
  const records = new Map<string, string>()
  const key = 'goddard.one.pending-sync:["east","/remote/task"]'
  const storage = {
    getItem: (k: string) => records.get(k) ?? null,
    setItem: (k: string, value: string) => records.set(k, value),
    removeItem: (k: string) => records.delete(k),
  }
  const opened: string[] = []
  const palette = (id: string) => paletteGit(
    {
      id, status: 'idle', detail_loaded: false,
      workspace: { kind: 'worktree', path: '/remote/task', baseBranch: 'main' },
    } as AgentSession,
    client, 'east', '/remote', () => true, () => {},
    (open, mode) => { if (open && mode) opened.push(mode) }, () => {},
  )
  try {
    Object.defineProperty(globalThis, 'localStorage', { value: storage, configurable: true })
    await palette('task')!.run('pull-rebase')
    const stopped = palette('task')!
    expect(stopped.commands.map(([action]) => action)).toEqual(['review', 'merge', 'abort', 'resolved'])
    expect(stopped.commit).toBeNull()
    expect(stopped.land).toBeNull()
    expect(stopped.canChange).toBeFalse()
    await stopped.run('review')
    expect(opened).toEqual(['sync', 'sync'])
    expect(calls.filter((op) => op.type === 'pullUpstream')).toHaveLength(1)
    const replacement = JSON.stringify({
      ...JSON.parse(records.get(key)!),
      target: { branch: 'topic', taskId: 'task', original: 'main', destination: 'dev' },
    })
    records.set(key, replacement)
    await stopped.run('review')
    await stopped.run('resolved')
    expect(records.get(key)).toBe(replacement)
    expect(opened).toHaveLength(2)
    expect(palette('sibling')).toBeNull()
    await palette('task')!.run('review')
    expect(opened).toHaveLength(3)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('partial base recovery exposes only the next safe step to its original task', () => {
  const target = { branch: 'topic', taskId: 'task', original: 'main', destination: 'dev' }
  const actions = (fields: object, owner?: string) =>
    paletteGitEntries(JSON.stringify({ attempt: 'one', target, ...fields }), owner)
      .map(([kind]) => kind)
  const stopped = {
    resolvingBase: true,
    stoppedHead: 'abc',
    conflict: { in_progress: 'rebase', files: ['a.ts'] },
  }
  expect(actions(stopped)).toEqual([])
  expect(actions(stopped, 'sibling')).toEqual([])
  expect(actions(stopped, 'task')).toEqual(['review'])
  expect(actions({ completedHead: 'done' }, 'task')).toEqual(['save', 'resolved'])
  expect(actions({ completedHead: null }, 'task')).toEqual(['resolved'])
})

test('a changed detached HEAD cannot send pull conflict instructions to chat', async () => {
  const { run, client, storage, state } = fixture()
  await run('pull-rebase')
  const record = state.raw!
  const drafts: string[] = []
  const resolve = () => resolveSyncInChat(
    client, '/remote/task', storage, 'key', record, () => state.current,
    async (text) => { drafts.push(text) },
  )
  state.head = 'different'
  await expect(resolve()).rejects.toThrow('no longer matches')
  expect(drafts).toHaveLength(0)
  expect(state.raw).toBe(record)
  state.head = 'abc'
  await resolve()
  expect(drafts).toHaveLength(1)
  expect(drafts[0]).toContain('git pull --rebase')
})

test('standalone palette push stops if legacy history moves during reinspection', async () => {
  const { run, calls, state } = fixture()
  let inspections = 0
  state.inspect = () => {
    if (++inspections === 2) state.head = 'replaced'
  }
  await expect(run('push')).rejects.toThrow('commit changed')
  expect(calls.map(call => call.type)).toEqual([
    'inspectGitPanel', 'listCommits', 'inspectGitPanel', 'listCommits',
  ])
})


test('a new palette rebase conflict releases its lock before automatic resolution and cannot replay', async () => {
  const { client, calls } = fixture()
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => data.set(key, value),
    removeItem: (key: string) => data.delete(key),
  }
  const opened: string[] = []
  const palette = () => paletteGit(
    null, client, 'local', '/repo', () => true, () => {}, () => {}, () => {}, undefined,
    (conflict) => {
      expect(pendingGitOperation(conflict.checkout)).toBeUndefined()
      expect('canMerge' in conflict && conflict.canMerge).toBeTrue()
      opened.push(conflict.target.cwd)
    },
  )
  try {
    Object.defineProperty(globalThis, 'localStorage', { value: storage, configurable: true })
    await palette()!.run('pull-rebase')
    expect(opened).toEqual(['/repo'])
    await palette()!.run('pull-rebase')
    expect(opened).toEqual(['/repo'])
    expect(calls.filter((op) => op.type === 'pullUpstream')).toHaveLength(1)
  } finally {
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('palette rechecks commit recovery before pushing and refreshes the original task after navigation', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const { state, calls, client } = fixture()
  const records = new Map<string, string>()
  const key = 'goddard.one.pending-commit:["east","/remote/task"]'
  let unreadable = false
  const storage = {
    getItem: (k: string) => {
      if (unreadable) throw new Error('Storage unavailable')
      return records.get(k) ?? null
    },
    setItem: (k: string, value: string) => records.set(k, value),
    removeItem: (k: string) => records.delete(k),
  }
  const task = {
    id: 'task', status: 'idle', detail_loaded: false,
    workspace: { kind: 'worktree', path: '/remote/task', baseBranch: 'main' },
  } as AgentSession
  try {
    Object.defineProperty(globalThis, 'localStorage', { value: storage, configurable: true })
    const palette = () => paletteGit(
      task, client, 'east', '/remote', () => state.current, () => {}, () => {}, () => {},
    )!
    let inspections = 0
    state.inspect = () => {
      if (++inspections === 2) records.set(key, 'other commit')
    }
    await palette().run('push')
    expect(records.get(key)).toBe('other commit')
    expect(calls.some(op => op.type === 'push')).toBeFalse()

    records.clear()
    state.inspect = () => { unreadable = true }
    await palette().run('push')
    expect(unreadable).toBeTrue()
    expect(calls.some(op => op.type === 'push')).toBeFalse()
    unreadable = false
    state.inspect = () => {}

    const refreshed: string[] = []
    for (const id of ['task', 'other'])
      subscribeWorkspaceInvalidation(client, id, () => refreshed.push(id))
    state.afterPush = () => { state.current = false }
    await palette().run('push')
    expect(calls.filter(op => op.type === 'push')).toHaveLength(1)
    expect(refreshed).toEqual(['task'])
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('a docked shell keeps commit and sync while task actions use the original worktree', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const shell = fixture()
  const task = fixture()
  const records = new Map<string, string>()
  const notices: string[] = []
  const owner = {
    id: 'a', status: 'idle', detail_loaded: false,
    workspace: { kind: 'worktree', path: '/project/task', baseBranch: 'main' },
  } as AgentSession
  const commands = (composer: boolean) => paletteGit(
    composer ? owner : null,
    composer ? task.client : shell.client,
    composer ? 'local' : 'ssh',
    composer ? '/project' : '/shell',
    () => composer ? task.state.current : shell.state.current,
    message => notices.push(message), () => {}, () => {}, undefined, undefined, undefined, undefined, 'ja',
  )
  try {
    Object.defineProperty(globalThis, 'localStorage', {
      value: { getItem: (key: string) => records.get(key) ?? null }, configurable: true,
    })
    const { git, worktreeGit } = paletteGitTargets(true, true, commands)
    expect(git?.commit?.cwd).toBe('/shell')
    expect(git?.syncScope.client).toBe(shell.client)
    expect(worktreeGit?.land?.client).toBe(task.client)
    expect(worktreeGit?.land?.cwd).toBe('/project/task')
    expect(worktreeGit?.canChange).toBe(true)
    await worktreeGit?.choose('feature', 'main')
    expect(notices).toEqual(['すでに main をベースにしています'])
    task.state.current = false
    await worktreeGit?.land?.run()
    await worktreeGit?.choose('feature', 'other')
    await worktreeGit?.rebaseCurrent()
    expect(task.calls).toEqual([])
    expect(shell.calls).toEqual([])
    records.set('goddard.one.pending-commit:["local","/project/task"]', 'pending')
    const recovering = paletteGitTargets(true, true, commands)
    expect(recovering.worktreeGit?.land).toBeNull()
    expect(recovering.worktreeGit?.canChange).toBe(false)
    expect(recovering.git?.commit?.cwd).toBe('/shell')
    expect(paletteGitTargets(false, true, commands).worktreeGit).toBeNull()
    const normal = paletteGitTargets(true, false, () => commands(true))
    expect(normal.git).toBe(normal.worktreeGit)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('terminal palette pulls stop before dispatch when the terminal changes repositories', async () => {
  for (const action of ['pull', 'pull-rebase'] as const) {
    const { client, storage, calls, state } = fixture()
    await expect(runPaletteGit(
      client, '/remote/task', 'main', action, storage, 'key', () => state.current,
      undefined, undefined, 'en', async () => false,
    )).rejects.toThrow('terminal checkout changed')
    expect(calls.some(operation => operation.type === 'pullUpstream')).toBe(false)
    expect(state.raw).toBeNull()
  }
})

import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { chooseDraftWorkspace, workspaceDefaults } from './workspace-picker'
import { expect, test } from 'bun:test'
import type { AgentSession, BranchMetadata, Command, WakuClient } from '@waku/client'
import {
  selectableBranches,
  nextBranchIndex,
  applyBranchChoice,
  branchRows,
  branchSelection,
  employeeBranchLabel,
  changeComposerBranch,
  type BranchChoice,
} from './branch-choice'
import { pendingGitOperation, registerGitPanel } from './git-operation'
import { withWorkspaceUse } from './workspace-use'
import { remoteGitTarget } from './remote-git'

const base = {
  kind: 'worktree' as const,
  name: 'topic',
  path: '/linked',
  baseBranch: 'dev',
  branch: null,
}
function session(id: string, patch: Partial<AgentSession> = {}) {
  return {
    id,
    project_id: 'project',
    metadata_revision: 3,
    status: 'idle',
    turns: [],
    messages: [],
    workspace: base,
    ...patch,
  } as AgentSession
}
const snapshot: BranchMetadata = {
  repository: '/repo',
  current: null,
  detached_head: 'abc123',
  default_branch: 'main',
  remote_default: 'main',
  origin_url: null,
  branches: [],
}
const reset: BranchChoice = { kind: 'branch', mode: 'reset', name: 'next' }
const checkout: BranchChoice = { kind: 'branch', mode: 'checkout', name: 'next' }
const active = () => true
function fixture(sessions: AgentSession[]) {
  const commands: Command[] = []
  const control = { read: () => {}, lostSave: false, disconnect: () => {} }
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: string) => void) {
      control.disconnect = () => listener('disconnected')
      return () => {
        control.disconnect = () => {}
      }
    },
    async request(command: Command) {
      commands.push(command)
      if (command.type === 'loadTaskState') {
        control.read()
        return { type: 'taskState', sessions, projects: [{ id: 'project', path: '/repo' }] }
      }
      if (command.type === 'workspace')
        return {
          type: 'workspace',
          result: {
            type: 'branchChanged',
            snapshot: {
              ...snapshot,
              current: command.operation.type === 'resetWorktree' ? null : 'next',
            },
          },
        }
      if (command.type === 'applySidebarIntent') {
        if (control.lostSave) throw new Error('connection lost')
        const edit = command.intent.edit
        if (edit.type === 'task' && edit.edit.type === 'workspace')
          return {
            type: 'sidebarIntent',
            result: { type: 'task', session: session(edit.id, { workspace: edit.edit.workspace }) },
          }
      }
      throw new Error('Unexpected command ' + command.type)
    },
  } as unknown as WakuClient
  return { client, commands, control }
}
test('branch labels distinguish planned bases, draft resets and detached checkouts', () => {
  expect(branchSelection(session('draft'), snapshot)).toEqual({
    mode: 'reset',
    label: 'dev',
    selected: 'dev',
  })
  expect(branchSelection(session('draft'), { ...snapshot, current: 'manual' }).selected).toBe(
    'manual',
  )
  expect(
    branchSelection(session('plan', { workspace: { kind: 'newWorktree' } }), snapshot),
  ).toMatchObject({ mode: 'plan', selected: 'main' })
  expect(
    branchSelection(session('borrowed', { workspace: { ...base, borrowed: true } }), snapshot),
  ).toEqual({ mode: 'checkout', selected: 'abc123', label: 'abc123 (dev)' })
  expect(branchSelection(session('started', { detail_loaded: false }), snapshot).mode).toBe(
    'checkout',
  )
  expect(branchSelection(session('local', { workspace: { kind: 'local' } }), snapshot).label).toBe(
    'abc123 (main)',
  )
})
test('exact matches beat selection, then token position and 30-day recency order matching branches', () => {
  const now = 10000000
  const entries = ['feat/old', 'fix/feat', 'feat/new', 'feat', 'other'].map((name) => ({
    name,
    checked_out_elsewhere: false,
    last_commit_at: name === 'feat/new' ? now : 0,
  }))
  const names = (query: string) =>
    branchRows(entries, 'fix/feat', query, now).map((row) => row.name)
  expect(names(' FeAT ')).toEqual(['feat', 'fix/feat', 'feat/new', 'feat/old'])
  expect(names('new feat')).toEqual(['feat/new'])
  expect(names('')).toEqual(['fix/feat', 'feat/new', 'feat', 'feat/old', 'other'])
})
test('planned bases are local draft edits and materialized bases reset in place without claiming the branch', async () => {
  const { client, commands } = fixture([])
  const plan = session('plan', { workspace: { kind: 'newWorktree' } })
  expect(
    await applyBranchChoice(client, plan, '/repo', { ...reset, mode: 'plan' }, true, active),
  ).toEqual({ kind: 'newWorktree', baseBranch: 'next' })
  expect(commands).toHaveLength(0)
  expect(await applyBranchChoice(client, session('draft'), '/linked', reset, true, active)).toEqual(
    { ...base, baseBranch: 'next' },
  )
  expect(commands.slice(1)).toEqual([
    { type: 'workspace', operation: { type: 'resetWorktree', path: '/linked', base_ref: 'next' } },
  ])
})
test('borrowed, shared, started and reassigned worktrees cannot be hard reset', async () => {
  const task = session('original')
  for (const rows of [
    [{ ...task, workspace: { ...base, borrowed: true } }],
    [{ ...task, workspace: { ...base, adoptedBy: 'other' } }],
    [{ ...task, detail_loaded: false }],
    [task, session('sibling')],
    [{ ...task, status: 'working' as const }],
    [{ ...task, metadata_revision: 4 }],
  ]) {
    const { client, commands } = fixture(rows)
    await expect(applyBranchChoice(client, task, '/linked', reset, false, active)).rejects.toThrow()
    expect(commands.map((command) => command.type)).toEqual(['loadTaskState'])
  }
})
test('persisted borrowed checkout saves the returned branch under the original metadata revision', async () => {
  const task = session('borrowed', { workspace: { ...base, borrowed: true } })
  const { client, commands } = fixture([task])
  expect(await applyBranchChoice(client, task, '/linked', checkout, false, active)).toEqual({
    ...base,
    borrowed: true,
    branch: 'next',
  })
  expect(commands[1]).toEqual({
    type: 'workspace',
    operation: { type: 'checkoutBranch', cwd: '/linked', branch: 'next', create: false },
  })
  expect(commands[2]).toMatchObject({
    type: 'applySidebarIntent',
    intent: {
      expected_revision: 3,
      edit: { type: 'task', id: task.id, edit: { workspace: { borrowed: true, branch: 'next' } } },
    },
  })
})
test('a lost metadata acknowledgement reports the changed checkout without reissuing the switch', async () => {
  const task = session('lost', { detail_loaded: false })
  const { client, commands, control } = fixture([task])
  control.lostSave = true
  await expect(applyBranchChoice(client, task, '/linked', checkout, false, active)).rejects.toThrow(
    'Branch changed, but task metadata may be out of date.',
  )
  expect(commands.filter((command) => command.type === 'workspace')).toHaveLength(1)
})
test('remote creation shares Git panel locks and aborts if recovery starts or the connection drops', async () => {
  const task = session('remote', { workspace: { kind: 'local' } })
  const { client, commands, control } = fixture([])
  const daemon = remoteGitTarget('east', task, [{ id: 'project', path: '/repo' }])!.daemon
  const key = JSON.stringify([daemon, '/repo'])
  let pending = ''
  const storage = {
    getItem: (name: string) => (name === 'goddard.one.' + pending + ':' + key ? 'pending' : null),
  }
  const run = () =>
    changeComposerBranch(
      client,
      task,
      '/repo',
      daemon,
      { ...checkout, mode: 'create' },
      true,
      active,
      'scope',
      storage,
    )
  const states: boolean[] = []
  const remove = registerGitPanel(key, {
    available: () => true,
    changing: (value) => states.push(value),
  })
  try {
    for (pending of ['pending-sync', 'pending-commit']) {
      await expect(run()).rejects.toThrow('Another Git operation')
    }
    pending = ''
    await withWorkspaceUse(task.id, async () => {
      await expect(run()).rejects.toThrow('using this workspace')
    })
    expect(commands).toHaveLength(0)
    control.read = () => control.disconnect()
    await expect(run()).rejects.toThrow('connection changed')
    control.read = () => {
      pending = 'pending-sync'
    }
    await expect(run()).rejects.toThrow('connection changed')
    expect(commands.every((c) => c.type === 'loadTaskState')).toBe(true)
    pending = ''
    control.read = () => {}
    let refreshed = 0
    subscribeWorkspaceInvalidation(client, 'shared', () => refreshed++, '/repo')
    const start = run()
    expect(pendingGitOperation(key)).toBeDefined()
    await expect(run()).rejects.toThrow('Another Git operation')
    await start
    expect(refreshed).toBe(1)
    expect(commands.at(-1)).toEqual({
      type: 'workspace',
      operation: { type: 'checkoutBranch', cwd: '/repo', branch: 'next', create: true },
    })
    expect(pendingGitOperation(key)).toBeUndefined()
    expect(states).toEqual([true, false, true, false, true, false, true, false])
  } finally {
    remove()
  }
})

test('keyboard actions skip occupied checkouts and wrap through creation, while base selection keeps all rows', () => {
  const rows = ['main', 'topic', 'dev'].map((name) => ({
    name,
    last_commit_at: null,
    checked_out_elsewhere: name === 'topic',
  }))
  expect(selectableBranches(rows, 'checkout').map((row) => row.name)).toEqual(['main', 'dev'])
  expect(selectableBranches(rows, 'reset')).toEqual(rows)
  expect(selectableBranches(rows, 'plan')).toEqual(rows)
  expect(nextBranchIndex(null, -1, 3)).toBe(2)
  expect(nextBranchIndex(2, 1, 3)).toBe(0)
  expect(nextBranchIndex(0, -1, 3)).toBe(2)
  expect(nextBranchIndex(null, 1, 0)).toBeNull()
})

test('a planned remote draft records its base without opening a checkout or reading recovery journals', async () => {
  const { client, commands } = fixture([])
  const task = session('remote-plan', { workspace: { kind: 'newWorktree' } })
  const result = await chooseDraftWorkspace(
    client,
    task,
    '/repo',
    { ...checkout, mode: 'plan' },
    workspaceDefaults,
    active,
  )
  expect(result).toEqual({ kind: 'newWorktree', baseBranch: 'next' })
  expect(commands).toEqual([])
})

test('a draft persisted or moved while its menu is open cannot switch the old checkout', async () => {
  const task = session('stale', { workspace: { kind: 'local' } })
  const { client, commands } = fixture([task])
  await expect(applyBranchChoice(client, task, '/repo', checkout, true, active)).rejects.toThrow(
    'task changed',
  )
  await expect(
    applyBranchChoice(client, task, '/different', checkout, false, active),
  ).rejects.toThrow('workspace changed')
  expect(commands.every((command) => command.type === 'loadTaskState')).toBe(true)
})

test('employee footer uses the task branch until checkout metadata confirms a branch or non-repository', () => {
  const task = session('employee', { workspace: { ...base, branch: 'topic' } })
  expect(employeeBranchLabel(task, undefined, 'detached')).toBe('topic')
  expect(employeeBranchLabel(session('employee'), undefined, 'detached')).toBe('dev')
  expect(employeeBranchLabel(task, { ...snapshot, current: 'live' }, 'detached')).toBe('live')
  expect(employeeBranchLabel(task, null, 'detached')).toBeNull()
  const local = session('local', { workspace: { kind: 'local' } })
  expect(employeeBranchLabel(local, undefined, 'detached')).toBe('detached')
  expect(employeeBranchLabel(local, { ...snapshot, detached_head: null }, 'detached')).toBe(
    'detached (main)',
  )
  const planned = session('planned', { workspace: { kind: 'newWorktree', baseBranch: 'release' } })
  expect(employeeBranchLabel(planned, undefined, 'detached')).toBe('release')
})

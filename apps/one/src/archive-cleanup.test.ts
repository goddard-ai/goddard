import { beginGitOperation, pendingGitOperation } from './git-operation'
import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { cleanupArchivedWorkspace, cleanupSweptWorkspace } from './archive-cleanup'
import { withWorkspaceUse } from './workspace-use'

function fixture(chat = false) {
  const path = chat ? '/chats/2026-12-19/example' : '/linked'
  const projectPath = chat ? path : '/repo'
  const task = {
    id: 'task',
    project_id: 'p',
    metadata_revision: 5,
    archived_at: 123,
    status: 'idle',
    workspace: chat ? { kind: 'local' } : { kind: 'worktree', name: 'linked', path },
  } as AgentSession
  const state = {
    landing: null as 'queued' | 'running' | 'finished' | null,
    committedOnly: false,
    checkpointFailed: false,
    recovered: false,
    hasCheckpoint: false,
    beforeRemoval: undefined as ((ids: readonly string[]) => void) | undefined,
    sessions: [task],
    runtime: null as string | null,
    verified: true,
    held: false,
    current: true,
    main: false,
    afterVerify: () => {},
    onRemove: async () => {},
    projectPath,
  }
  const records = new Map<string, string>()
  const calls: string[] = []
  const client = {
    connected: true,
    get landingQueueAvailable() { return state.landing !== null },
    request: async (command: any, id?: string) => {
      if (command.type === 'loadTaskState')
        return {
          type: 'taskState',
          projectlessRoot: '/chats',
          projects: [{ id: 'p', path: state.projectPath }],
          sessions: state.sessions,
        }
      if (command.type === 'attachSession') {
        calls.push('runtime:' + id)
        return { type: 'sessionRuntime', runtimeId: state.runtime }
      }
      if (command.type === 'hydrateSession')
        return {
          type: 'session',
          session: {
            ...task,
            id: command.sessionId,
            turns: [{ status: 'completed', checkpoint: state.hasCheckpoint ? {} : null }],
          },
        }
      const op = command.operation
      calls.push(op.type)
      function reply(result: unknown) {
        return { type: 'workspace', result }
      }
      const job = { id: 'job', queueId: 'queue', cwd: path, taskId: task.id, kind: 'land', state: state.landing }
      switch (op.type) {
        case 'landingQueue':
          return reply({ type: 'landingQueue', snapshot: { queueId: 'queue', jobs: [job] } })
        case 'landingJob':
          return reply({ type: 'landingJob', job: {
            ...job, result: { type: 'land', outcome: { conflict: { base: 'main' } } },
          } })
        case 'listWorktrees':
          return reply({ type: 'repoWorktrees', entries: [{ path, isMain: state.main }] })
        case 'captureCommittedRef':
        case 'captureRef':
          expect(op.cwd).toBe(path)
          expect(op.git_ref).toMatch(/^refs\/waku\/session-(task|second)-archive$/)
          return reply({ type: 'ack' })
        case 'hasRef':
          state.afterVerify()
          return reply({ type: 'bool', value: state.verified })
        case 'removeWorktree':
          expect(op).toEqual({ type: 'removeWorktree', path, force: true })
          await state.onRemove()
          return reply({ type: 'ack' })
        case 'archiveProjectlessWorkspace':
          expect(op.path).toBe(path)
          return reply({ type: 'ack' })
        default:
          throw new Error(op.type)
      }
    },
  } as unknown as WakuClient
  const cleanup = (sweep = false) =>
    (sweep ? cleanupSweptWorkspace : cleanupArchivedWorkspace)(client, task, {
      git: {
        daemon: 'local',
        rewindScope: 'desktop',
        storage: { getItem: (key: string) => records.get(key) ?? null },
      },
      committedOnly: state.committedOnly,
      projectPath,
      recovered: () => state.recovered,
      beforeRemoval: state.beforeRemoval,
      current: () => state.current,
      held: () => state.held,
      checkpoint: async (id) => {
        calls.push('checkpoint:' + id)
        if (state.checkpointFailed) throw new Error('Checkpoint failed')
      },
    })
  return { state, calls, task, cleanup, records }
}

test('sweep cleanup requires an explicit current dormancy receipt and no live sibling', async () => {
  const { task, state, cleanup, calls } = fixture()
  task.archived_at = null
  task.dormant_at = 125
  task.updated_at = 125
  task.pinned_at = null
  state.sessions.push({ ...task, id: 'second', dormant_at: null })
  expect(await cleanup(true)).toBe(false)
  expect(calls).not.toContain('removeWorktree')
  state.sessions[1] = { ...task, id: 'second' }
  expect(await cleanup(true)).toBe(true)
  expect(calls.at(-1)).toBe('removeWorktree')
})

test('restoring or waking a swept task prevents its worktree removal', async () => {
  for (const change of ['restore', 'activity', 'pin']) {
    const { task, state, cleanup, calls } = fixture()
    task.archived_at = null
    task.dormant_at = 125
    task.updated_at = 125
    task.pinned_at = null
    state.afterVerify = () => {
      state.sessions = [
        {
          ...task,
          dormant_at: change === 'restore' ? null : task.dormant_at,
          updated_at: change === 'activity' ? 126 : task.updated_at,
          pinned_at: change === 'pin' ? 126 : null,
        },
      ]
    }
    expect(await cleanup(true)).toBe(false)
    expect(calls).not.toContain('removeWorktree')
  }
})

test('sweep never archives a projectless local workspace', async () => {
  const { task, calls, cleanup } = fixture(true)
  task.archived_at = null
  task.dormant_at = 125
  task.updated_at = 125
  expect(await cleanup(true)).toBe(false)
  expect(calls).toEqual([])
})

test('all siblings must retire before capturing and verifying each archive ref', async () => {
  const { state, calls, task, cleanup } = fixture()
  state.sessions.push({ ...task, id: 'second', archived_at: null })
  expect(await cleanup()).toBe(false)
  expect(calls).toEqual([])
  state.sessions[1] = { ...task, id: 'second' }
  expect(await cleanup()).toBe(true)
  expect(calls).toEqual([
    'checkpoint:second',
    'checkpoint:task',
    'runtime:second',
    'runtime:task',
    'listWorktrees',
    'captureRef',
    'hasRef',
    'captureRef',
    'hasRef',
    'runtime:second',
    'runtime:task',
    'removeWorktree',
  ])
})
test('a missing snapshot blocks forced removal', async () => {
  const { state, calls, cleanup } = fixture()
  state.verified = false
  await expect(cleanup()).rejects.toThrow('verify')
  expect(calls).not.toContain('removeWorktree')
})
test('busy, queued, selected, attached, borrowed, adopted and primary checkouts are retained', async () => {
  for (const reason of [
    'busy',
    'queued',
    'held',
    'attached',
    'borrowed',
    'adopted',
    'main',
    'revision',
    'prompt',
  ]) {
    const { state, calls, task, cleanup } = fixture()
    if (reason === 'busy') task.status = 'working'
    if (reason === 'queued') task.queued_messages = [{} as never]
    if (reason === 'held') state.held = true
    if (reason === 'attached') state.runtime = 'runtime'
    if (reason === 'borrowed' && task.workspace?.kind === 'worktree') task.workspace.borrowed = true
    if (reason === 'adopted' && task.workspace?.kind === 'worktree')
      task.workspace.adoptedBy = 'other'
    if (reason === 'main') state.main = true
    if (reason === 'revision') state.sessions = [{ ...task, metadata_revision: 6 }]
    expect(await (reason === 'prompt' ? withWorkspaceUse(task.id, cleanup) : cleanup())).toBe(false)
    expect(calls).not.toContain('captureRef')
    expect(calls).not.toContain('removeWorktree')
  }
})
test('an undo, fresh runtime, terminal, or disconnect after verification cancels removal', async () => {
  for (const reason of ['undo', 'runtime', 'held', 'disconnect']) {
    const { state, calls, task, cleanup } = fixture()
    state.afterVerify = () => {
      if (reason === 'undo') state.sessions = [{ ...task, archived_at: null }]
      if (reason === 'runtime') state.runtime = 'new'
      if (reason === 'held') state.held = true
      if (reason === 'disconnect') state.current = false
    }
    expect(await cleanup()).toBe(false)
    expect(calls).not.toContain('removeWorktree')
  }
})
test('restore starting during final removal waits for the daemon acknowledgment', async () => {
  const { state, calls, cleanup, task } = fixture()
  let restore!: Promise<void>
  state.onRemove = async () => {
    restore = withWorkspaceUse(task.id, async () => {
      calls.push('restore')
    })
    await Promise.resolve()
    calls.push('ack')
  }
  await cleanup()
  await restore
  expect(calls.slice(-3)).toEqual(['removeWorktree', 'ack', 'restore'])
})
test('projectless zip requires every task retired and the original project path', async () => {
  const { state, calls, cleanup, task } = fixture(true)
  state.sessions.push({ ...task, id: 'second', archived_at: null })
  expect(await cleanup()).toBe(false)
  state.sessions.pop()
  const original = state.projectPath
  state.projectPath = '/chats/other'
  expect(await cleanup()).toBe(false)
  state.projectPath = original
  expect(await cleanup()).toBe(true)
  expect(calls.at(-1)).toBe('archiveProjectlessWorkspace')
})

test('a changed sibling revision keeps the checkout', async () => {
  const { state, calls, cleanup, task } = fixture()
  state.sessions.push({ ...task, id: 'second' })
  state.afterVerify = () => {
    state.sessions[1] = { ...state.sessions[1]!, metadata_revision: 12 }
  }
  expect(await cleanup()).toBe(false)
  expect(calls).not.toContain('removeWorktree')
})

test('an ending checkpoint failure leaves the original workspace untouched', async () => {
  const { state, calls, cleanup } = fixture()
  state.checkpointFailed = true
  await expect(cleanup()).rejects.toThrow('Checkpoint failed')
  expect(calls).toEqual(['checkpoint:task'])
})

test('restart requires a completed checkpoint and consumed journal before removal', async () => {
  const { state, calls, cleanup } = fixture()
  state.recovered = true
  expect(await cleanup()).toBe(false)
  expect(calls).not.toContain('captureRef')
  state.hasCheckpoint = true
  state.beforeRemoval = () => {
    throw new Error('journal unavailable')
  }
  await expect(cleanup()).rejects.toThrow('journal unavailable')
  expect(calls).not.toContain('removeWorktree')
  state.beforeRemoval = (ids) => calls.push('consume:' + ids.join(','))
  expect(await cleanup()).toBe(true)
  expect(calls.slice(-2)).toEqual(['consume:task', 'removeWorktree'])
})

test('clean archive requires a verified committed ref before removing an exclusive checkout', async () => {
  for (const mode of ['verified', 'failed', 'shared', 'late-share']) {
    const { cleanup, state, calls, task } = fixture()
    state.committedOnly = true
    state.verified = mode !== 'failed'
    const share = () => {
      state.sessions.push({ ...task, id: 'second' })
    }
    if (mode === 'shared') share()
    if (mode === 'late-share') state.afterVerify = share
    if (mode === 'failed') await expect(cleanup()).rejects.toThrow('verify')
    else expect(await cleanup()).toBe(mode === 'verified')
    expect(calls).not.toContain('captureRef')
    expect(calls.includes('captureCommittedRef')).toBe(mode !== 'shared')
    expect(calls.includes('removeWorktree')).toBe(mode === 'verified')
  }
})

test('cleanup reserves the checkout from snapshot through removal and releases it on failure', async () => {
  const checkout = JSON.stringify(['local', '/linked'])
  const { state, cleanup, calls } = fixture()
  const release = beginGitOperation(checkout)!
  try {
    expect(await cleanup()).toBeFalse()
    expect(calls).not.toContain('captureRef')
  } finally {
    release()
  }
  state.afterVerify = () => { expect(pendingGitOperation(checkout)).toBeDefined() }
  state.verified = false
  await expect(cleanup()).rejects.toThrow('verify')
  expect(pendingGitOperation(checkout)).toBeUndefined()
  state.verified = true
  state.onRemove = async () => { expect(beginGitOperation(checkout)).toBeNull() }
  expect(await cleanup()).toBeTrue()
  expect(pendingGitOperation(checkout)).toBeUndefined()
})

test('cleanup defers for Git recovery or any sibling rewind, even after snapshot verification', async () => {
  for (const key of [
    'goddard.one.pending-sync:["local","/linked"]',
    'goddard.one.pending-commit:["local","/linked"]',
    'goddard.one.legacy-landing:["local","/linked"]',
    'goddard.one.rewind.v1:desktop:second',
  ]) {
    const { state, cleanup, calls, records, task } = fixture()
    state.sessions.push({ ...task, id: 'second' })
    records.set(key, 'pending')
    expect(await cleanup()).toBeFalse()
    expect(calls).not.toContain('captureRef')
    records.clear()
    state.afterVerify = () => { records.set(key, 'late') }
    state.beforeRemoval = () => calls.push('consume')
    expect(await cleanup()).toBeFalse()
    expect(calls).not.toContain('consume')
    expect(calls).not.toContain('removeWorktree')
    expect(records.get(key)).toBe('late')
  }
})

test('a recovery record arriving during clean archive invalidates the discard confirmation', async () => {
  const { state, cleanup, records, calls } = fixture()
  state.committedOnly = true
  state.afterVerify = () => { records.set('goddard.one.pending-sync:["local","/linked"]', 'new') }
  await expect(cleanup()).rejects.toThrow('Uncommitted files were kept')
  expect(calls).not.toContain('removeWorktree')
  expect(pendingGitOperation('["local","/linked"]')).toBeUndefined()
})

test('after restart cleanup rechecks the landing queue and waits for conflict acknowledgement', async () => {
  const { state, cleanup, records, calls } = fixture()
  state.landing = 'queued'
  expect(await cleanup()).toBeFalse()
  expect(calls).not.toContain('captureRef')
  state.landing = 'running'
  expect(await cleanup()).toBeFalse()
  state.landing = 'finished'
  expect(await cleanup()).toBeFalse()
  expect(calls).toContain('landingJob')
  records.set('goddard.one.landing-ack:["local","/linked","job"]', 'resolved')
  state.afterVerify = () => { state.landing = 'running' }
  expect(await cleanup()).toBeFalse()
  expect(calls).not.toContain('removeWorktree')
  state.landing = 'finished'
  state.afterVerify = () => {}
  expect(await cleanup()).toBeTrue()
})

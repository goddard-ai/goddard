import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient, ArchivePreview } from '@waku/client'
import {
  archiveTask,
  removeArchivedTask,
  sweepTask,
  undoTaskArchive,
  type ArchiveContext,
  type ArchiveWarning,
} from './task-archive'

function fixture(worktree = false) {
  const task = {
    id: 'a',
    project_id: 'p',
    metadata_revision: 4,
    status: 'idle',
    detail_loaded: false,
    workspace: worktree
      ? { kind: 'worktree', path: '/checkout', baseBranch: 'main' }
      : { kind: 'local' },
  } as AgentSession
  const state = {
    task,
    preview: { files: [], unpushed_commits: [] } as ArchivePreview | null,
    runtime: 'first',
    roster: { employees: [] as {sessionId:string;identity:{id:string};expired:boolean}[], planning: [] as {sessionId:string;finalizedAt:number}[] },
    turnId: 'turn',
    blocked: false,
    children: [] as AgentSession[],
  }
  const calls: string[] = []
  const warnings: ArchiveWarning[] = []
  let generation = 0
  const client = {
    connected: true,
    request: async (command: any, id?: string, runtime?: string) => {
      calls.push(command.type)
      switch (command.type) {
        case 'boss':
          expect(command.operation).toEqual({type:'view'})
          return {type:'boss', result:{type:'state',state:state.roster}}
        case 'loadTaskState':
          return {
            type: 'taskState',
            projects: [{ id: 'p', path: '/repo' }],
            sessions: [state.task, ...state.children],
          }
        case 'workspace':
          expect(command.operation).toEqual({
            type: 'inspectArchivePreview',
            cwd: '/checkout',
            base: 'main',
            eligibility_only: false,
          })
          return { type: 'workspace', result: { type: 'archivePreview', preview: state.preview } }
        case 'hydrateSession':
          return { type: 'session', session: { ...state.task, turns: [{ id: state.turnId }] } }
        case 'attachSession':
          expect(id).toBe(task.id)
          return { type: 'sessionRuntime', runtimeId: state.runtime }
        case 'cancel':
        case 'cancelComputerUse':
          expect([id, runtime]).toEqual(['a', 'first'])
          return { type: 'ack' }
        case 'closeSession':
          expect([id, runtime]).toEqual(['a', state.runtime])
          return { type: 'ack' }
        case 'applySidebarIntent': {
          const intent = command.intent
          expect(intent.expected_revision).toBe(state.task.metadata_revision)
          if (intent.edit.edit.type === 'placement') {
            expect(intent.expected.edit).toEqual({
              type: 'placement',
              dormant_at: state.task.dormant_at ?? null,
              dormant_exempt_until: state.task.dormant_exempt_until ?? null,
              pinned_at: state.task.pinned_at ?? null,
            })
            if (state.blocked)
              return {
                type: 'sidebarIntent',
                result: { type: 'blocked', reason: 'revision conflict' },
              }
            state.task = { ...state.task, metadata_revision: generation + 4, ...intent.edit.edit }
            return { type: 'sidebarIntent', result: { type: 'task', session: state.task } }
          }
          expect(intent.expected).toEqual({
            type: 'task',
            id: 'a',
            edit: { type: 'archive', archived_at: state.task.archived_at ?? null },
          })
          expect(intent.generation).toBe(generation)
          if (state.blocked)
            return {
              type: 'sidebarIntent',
              result: { type: 'blocked', reason: 'revision conflict' },
            }
          if (intent.edit.edit.archived_at != null)
            state.children = state.children.filter(child => child.side_chat_of !== state.task.id)
          state.task = {
            ...state.task,
            metadata_revision: generation + 4,
            archived_at: intent.edit.edit.archived_at,
          }
          return { type: 'sidebarIntent', result: { type: 'task', session: state.task } }
        }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const context: ArchiveContext = {
    client,
    clientId: 'client',
    generation: () => ++generation,
    current: () => true,
    confirm: async (warning) => {
      warnings.push(warning)
      return true
    },
  }
  return { context, state, calls, warnings }
}

test('sweep confirms and stops the current turn before closing and moving the task to Dormant', async () => {
  const { context, state, calls, warnings } = fixture(true)
  state.task = { ...state.task, status: 'working', pinned_at: 10 }
  state.preview = { files: [{ path: 'a', status: 'M' }], unpushed_commits: [] }
  const swept = await sweepTask(context, state.task, null)
  expect(warnings[0]?.sweep).toBe(true)
  expect(swept?.dormant_at).toBeGreaterThan(0)
  expect(swept?.pinned_at).toBeNull()
  expect(calls).toContain('cancelComputerUse')
  expect(calls.indexOf('cancelComputerUse')).toBeLessThan(calls.indexOf('closeSession'))
  expect(calls.indexOf('cancel')).toBeLessThan(calls.indexOf('closeSession'))
  expect(calls.indexOf('closeSession')).toBeLessThan(calls.indexOf('applySidebarIntent'))
})

test('cancelled or stale sweep does not close or mutate a task', async () => {
  const { context, state, calls } = fixture(true)
  state.preview = { files: [{ path: 'a', status: 'M' }], unpushed_commits: [] }
  context.confirm = async () => false
  expect(await sweepTask(context, state.task, null)).toBeNull()
  await expect(sweepTask(context, { ...state.task, metadata_revision: 1 }, null)).rejects.toThrow(
    'changed elsewhere',
  )
  expect(calls).not.toContain('closeSession')
  expect(calls).not.toContain('applySidebarIntent')
})

test('local archive and undo only update metadata using successive receipts', async () => {
  const { state, calls, context, warnings } = fixture()
  const saved = await archiveTask(context, state.task)
  expect(saved?.archived_at).toBeGreaterThan(0)
  expect(warnings).toEqual([])
  expect((await undoTaskArchive(context, saved!)).archived_at).toBeNull()
  expect(calls).toEqual([
    'loadTaskState',
    'applySidebarIntent',
    'loadTaskState',
    'applySidebarIntent',
  ])
  await expect(undoTaskArchive(context, saved!)).rejects.toThrow('changed elsewhere')
})
test('removal rechecks archive ownership, activity and transcript identity before sending a command', async () => {
  for (const edit of [
    { archived_at: null }, { metadata_revision: 6 }, { project_id: 'other' },
    { status: 'working' as const }, { updated_at: 100 }, { history_generation: 2 },
    { boss_managed: true }, { side_chat_of: 'parent' }, { friend_peer_id: 'peer' },
  ]) {
    const { state, calls, context } = fixture()
    const archived = { ...state.task, archived_at: 9 }
    state.task = { ...archived, ...edit }
    await expect(removeArchivedTask(context, archived)).rejects.toThrow()
    expect(calls).toEqual(['loadTaskState'])
  }
})

test('ordinary archive and restore never announce worktree inspection', async () => {
  const { context, state } = fixture()
  const progress: boolean[] = []
  context.inspecting = active => progress.push(active)
  const receipt = await archiveTask(context, state.task)
  expect(await undoTaskArchive(context, receipt!)).toMatchObject({ id: state.task.id })
  expect(progress).toEqual([])
})

test('worktree inspection failure and cancelled warnings never write', async () => {
  const { state, calls, context } = fixture(true)
  const progress: boolean[] = []
  context.inspecting = active => progress.push(active)
  state.preview = null
  await expect(archiveTask(context, state.task)).rejects.toThrow('safety check')
  expect(progress).toEqual([true, false])
  state.preview = { files: [{ path: 'a', status: 'M' }], unpushed_commits: ['local'] }
  context.confirm = async (warning) => {
    expect(progress).toEqual([true, false, true, false])
    expect(warning.preview).toEqual(state.preview!)
    return false
  }
  expect(await archiveTask(context, state.task)).toBeNull()
  expect(calls).not.toContain('applySidebarIntent')
})
test('confirmed running turn is stopped before saving, a settled turn is left alone', async () => {
  for (const settled of [false, true]) {
    const { state, calls, context } = fixture()
    state.task = { ...state.task, status: 'working' }
    context.confirm = async (warning) => {
      expect(warning.busy).toBe(true)
      if (settled) state.task = { ...state.task, status: 'idle' }
      return true
    }
    await archiveTask(context, state.task)
    expect(calls.includes('cancel')).toBe(!settled)
    expect(calls.includes('cancelComputerUse')).toBe(!settled)
    expect(calls.at(-1)).toBe('applySidebarIntent')
  }
})
test('a replacement runtime or a stale selection cannot be stopped or archived', async () => {
  const { state, calls, context } = fixture()
  state.task = { ...state.task, status: 'waiting' }
  context.confirm = async () => {
    state.runtime = 'replacement'
    return true
  }
  await expect(archiveTask(context, state.task)).rejects.toThrow('turn changed')
  await expect(archiveTask(context, { ...state.task, metadata_revision: 1 })).rejects.toThrow(
    'changed elsewhere',
  )
  expect(calls).not.toContain('cancel')
  expect(calls).not.toContain('applySidebarIntent')
})
test('failed or blocked intents cannot produce successful archive receipts', async () => {
  const { state, context } = fixture()
  state.blocked = true
  await expect(archiveTask(context, state.task)).rejects.toThrow('revision conflict')
  state.children = [{ side_chat_of: 'a' } as AgentSession]
  await expect(archiveTask(context, state.task)).rejects.toThrow('side chats')
  context.current = () => false
  await expect(archiveTask(context, state.task)).rejects.toThrow('connection changed')
})

test('a fresh turn on the same runtime invalidates confirmation even at the same timestamp', async () => {
  const { state, context, calls } = fixture()
  state.task = { ...state.task, status: 'working' }
  context.confirm = async () => {
    state.turnId = 'other'
    return true
  }
  await expect(archiveTask(context, state.task)).rejects.toThrow('turn changed')
  expect(calls).not.toContain('cancel')
  expect(calls).not.toContain('applySidebarIntent')
})

test('cleanup requires an exclusive managed worktree at both preview and confirmation', async () => {
  for (const mode of ['owned', 'shared', 'became-shared', 'borrowed', 'commits', 'sweep']) {
    const { context, state, calls } = fixture(true)
    state.preview = {
      files: mode === 'commits' ? [] : [{ path: 'dirty', status: 'M' }],
      unpushed_commits: ['commit'],
    }
    if (mode === 'borrowed' && state.task.workspace?.kind === 'worktree')
      state.task.workspace.borrowed = true
    const share = () => {
      state.children.push({ ...state.task, id: 'other' })
    }
    if (mode === 'shared') share()
    let committedOnly = false
    context.committedOnly = () => {
      committedOnly = true
    }
    context.confirm = async (warning) => {
      expect(!!warning.canClean).toBe(mode === 'owned' || mode === 'became-shared')
      if (mode === 'became-shared') share()
      return 'clean'
    }
    const operation =
      mode === 'sweep' ? sweepTask(context, state.task, null) : archiveTask(context, state.task)
    if (mode === 'owned') expect((await operation)?.archived_at).toBeGreaterThan(0)
    else await expect(operation).rejects.toThrow('cleaned')
    expect(committedOnly).toBe(mode === 'owned')
    expect(calls.includes('applySidebarIntent')).toBe(mode === 'owned')
  }
})

test('agent cleanup hydrates the original task and leaves its runtime and archive metadata alone', async () => {
  for (const mode of ['busy', 'idle', 'changed', 'offline']) {
    const { context, state, calls } = fixture(true)
    if (mode === 'busy') state.task.status = 'working'
    state.preview = { files: [], unpushed_commits: ['unpublished work'] }
    const queued: string[] = []
    context.queue = () => ({
      allowsComposerSend: () => mode !== 'offline',
      async enqueueArchiveCleanup(task) {
        expect(task.turns.at(-1)?.id).toBe('turn')
        queued.push(task.id)
        return 'queued'
      },
    })
    context.confirm = async (warning) => {
      expect(warning.canAskAgent).toBeTrue()
      if (mode === 'changed') state.task = { ...state.task, history_generation: 5 }
      return 'agent'
    }
    const operation = archiveTask(context, state.task)
    if (mode === 'changed' || mode === 'offline')
      await expect(operation).rejects.toThrow('unavailable')
    else expect(await operation).toBeNull()
    expect(queued).toEqual(mode === 'busy' || mode === 'idle' ? ['a'] : [])
    expect(calls).not.toContain('cancel')
    expect(calls).not.toContain('applySidebarIntent')
  }
})

test('only the original managed archive receipt can undo a plan archive', async () => {
  const { state, context } = fixture()
  state.task = {
    ...state.task,
    boss_managed: true,
    planning: { idea: 'Draft' } as AgentSession['planning'],
  }
  await expect(archiveTask(context, state.task)).rejects.toThrow()
  const receipt = await archiveTask(context, state.task, { type: 'plan' })
  expect(receipt?.archived_at).toBeGreaterThan(0)
  await expect(undoTaskArchive(context, { ...receipt! })).rejects.toThrow()
  expect((await undoTaskArchive(context, receipt!)).archived_at).toBeNull()
})

test('a plan finalized during workspace confirmation cannot be archived', async () => {
  const { state, context, calls } = fixture(true)
  state.task = {
    ...state.task,
    boss_managed: true,
    planning: { idea: 'Draft' } as AgentSession['planning'],
  }
  state.preview = { files: [{ path: 'notes', status: 'M' }], unpushed_commits: [] }
  context.confirm = async (warning) => {
    expect(warning.canClean).toBeUndefined()
    expect(warning.canAskAgent).toBeUndefined()
    state.roster.planning.push({ sessionId: 'a', finalizedAt: 4 })
    return true
  }
  await expect(archiveTask(context, state.task, { type: 'plan' })).rejects.toThrow('planning')
  expect(calls).not.toContain('applySidebarIntent')
})

test('cancelled shells archive directly but a revived employee blocks the archive', async () => {
  const { state, context, calls } = fixture()
  state.task = { ...state.task, boss_managed: true, detail_loaded: true, turns: [], messages: [] }
  const row = { sessionId: 'a', identity: { id: 'member' }, expired: false }
  state.roster.employees.push(row)
  const scope = { type: 'cancelled', employeeId: 'member' } as const
  await expect(archiveTask(context, state.task, scope)).rejects.toThrow('employee changed')
  expect(calls).not.toContain('applySidebarIntent')
  row.expired = true
  const receipt = await archiveTask(context, state.task, scope)
  expect(receipt?.archived_at).toBeGreaterThan(0)
  expect(calls).not.toContain('attachSession')
})


test('only a confirmed parent archive removes its side chats through the daemon intent', async () => {
  const { state, context, calls } = fixture(true)
  const child = { ...state.task, id: 'side', side_chat_of: state.task.id, status: 'working' as const }
  state.children = [child]
  state.preview = { files: [{ path: 'notes', status: 'M' }], unpushed_commits: [] }
  context.confirm = async () => false
  expect(await archiveTask(context, state.task)).toBeNull()
  expect(state.children).toEqual([child])
  expect(calls).not.toContain('applySidebarIntent')
  context.confirm = async () => true
  state.blocked = true
  await expect(archiveTask(context, state.task)).rejects.toThrow('revision conflict')
  expect(state.children).toEqual([child])
  state.blocked = false
  const saved = await archiveTask(context, state.task)
  expect(saved?.archived_at).toBeGreaterThan(0)
  expect(state.children).toEqual([])
  expect(calls).not.toContain('removeSession')
  expect(calls).not.toContain('closeSession')
})

test('sweep and mismatched children never take the archive cascade path', async () => {
  const { state, context, calls } = fixture()
  const child = { ...state.task, id: 'side', side_chat_of: state.task.id }
  state.children = [child]
  await expect(sweepTask(context, state.task, null)).rejects.toThrow('side chats')
  state.children = [{ ...child, project_id: 'other' }]
  await expect(archiveTask(context, state.task)).rejects.toThrow('side chats')
  expect(calls).not.toContain('applySidebarIntent')
})

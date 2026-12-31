import { existingCheckoutReply } from './existing-checkout.fixture'
import { expect, test } from 'bun:test'
import type { AgentSession, RepoWorktree, SessionWorkspace, WakuClient } from '@waku/client'
import { createFollowUpStore } from './follow-up-store'
import { newTask } from './new-task'
import { sendPrompt } from './send-prompt'
import { withWorkspaceUse } from './workspace-use'
import {
  repairTaskWorkspace,
  watchTaskRecovery,
  WorkspaceRecoveryRequired,
  RecoveryNoticeError,
} from './task-workspace-recovery'

const original: SessionWorkspace = { kind: 'worktree', name: 'original', path: '/original' }
const restore = { restore: true } as const
const main: RepoWorktree = { path: '/repo', head: 'abc', branch: 'dev', isMain: true }
function fixture(workspace: SessionWorkspace | null) {
  const task: AgentSession = {
    ...newTask('project'),
    workspace: { kind: 'newWorktree', baseBranch: 'dev' },
    pending_provider_context: 'prior',
    turns: [
      {
        id: 'old',
        turn_count: 1,
        status: 'completed',
        provider_turn_started: true,
        started_at: 1,
        completed_at: 2,
        checkpoint: null,
      },
    ],
  }
  const state = {
    live: task,
    saved: workspace,
    manualOnly: false,
    projectPath: '/repo',
    moveDuringRepair: false,
    echo: {} as Partial<AgentSession>,
    submissions: [] as unknown[],
    failSave: false,
    loseReply: false,
    entries: [main],
    interruptAt: '',
    watchers: new Set<(state: string) => void>(),
  }
  const calls: string[] = []
  const events: boolean[] = []
  const operations: unknown[] = []
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: string) => void) {
      state.watchers.add(listener)
      listener('connected')
      return () => state.watchers.delete(listener)
    },
    async request(command: Parameters<WakuClient['request']>[0]) {
      calls.push(command.type === 'workspace' ? command.operation.type : command.type)
      if (calls.at(-1) === state.interruptAt) {
        for (const listener of state.watchers) {
          listener('disconnected')
          listener('connected')
        }
      }
      switch (command.type) {
        case 'loadTaskState':
          return { type: 'taskState', projects: [{ id: 'project', path: state.projectPath }] }
        case 'hydrateSession':
          return { type: 'session', session: state.live }
        case 'workspace':
          operations.push(command.operation)
          if (command.operation.type === 'listWorktrees')
            return { type: 'workspace', result: { type: 'repoWorktrees', entries: state.entries } }
          const checkout = existingCheckoutReply(command)
          if (checkout) return checkout
          if (command.operation.type === 'recoverTaskWorkspace') {
            if (state.manualOnly && !command.operation.restore && !command.operation.path)
              return { type: 'workspace', result: { type: 'taskWorkspace', workspace: null } }
            if (state.moveDuringRepair) state.projectPath = '/moved'
            if (state.saved) state.live = { ...state.live, workspace: state.saved }
            if (state.loseReply) throw new Error('reply lost')
            return { type: 'workspace', result: { type: 'taskWorkspace', workspace } }
          }
          return { type: 'workspace', result: { type: 'ack' } }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'promptWithConfiguration':
          state.submissions.push(command)
          if (command.presentation?.fromDurableQueue)
            state.live.queued_messages = state.live.queued_messages?.filter(
              (item) => item.id !== command.messageId,
            )
          return { type: 'ack' }
        case 'saveTaskState':
          if (state.failSave) throw new Error('offline')
          state.live = { ...command.sessions[0]!, ...state.echo }
          return { type: 'taskStateSaved', sessions: [state.live] }
        default:
          throw new Error('Unexpected ' + command.type)
      }
    },
  } as unknown as WakuClient
  watchTaskRecovery(client, (event) => {
    if (event.id === task.id) events.push(event.required)
  })
  return {
    task,
    client,
    state,
    calls,
    operations,
    events,
    send: () => sendPrompt(client, task, 'review', async () => {}),
    repair: () => repairTaskWorkspace(client, task, '/repo', restore, () => true),
  }
}

test('resuming with missing or transferred checkout never creates a replacement', async () => {
  for (const workspace of [
    null,
    { ...original, adoptedBy: 'successor' },
    { kind: 'newWorktree' } as const,
  ]) {
    const f = fixture(workspace)
    await expect(f.send()).rejects.toBeInstanceOf(WorkspaceRecoveryRequired)
    expect(f.calls).toEqual(['hydrateSession', 'recoverTaskWorkspace'])
    expect(f.events).toEqual([true])
  }
})

test('resume checkpoints only the confirmed original directory', async () => {
  for (const workspace of [original, { kind: 'local' } as const]) {
    const f = fixture(workspace)
    await f.send()
    expect(f.operations).toEqual([
      { type: 'recoverTaskWorkspace', session_id: f.task.id, path: null, restore: false },
      ...(workspace.kind === 'worktree'
        ? [
            { type: 'hasRef', cwd: '/repo', git_ref: `refs/waku/session-${f.task.id}-archive` },
            {
              type: 'ensureWorktree',
              project_path: '/repo',
              path: '/original',
              branch: null,
              base_ref: `refs/waku/session-${f.task.id}-turn-1`,
            },
          ]
        : []),
      expect.objectContaining({
        type: 'captureTurnStart',
        cwd: workspace.kind === 'local' ? '/repo' : '/original',
      }),
    ])
    expect(f.calls).toContain('promptWithConfiguration')
    expect(f.calls).not.toContain('saveTaskState')
    expect(f.events).toEqual([false])
  }
})

test('a moved checkout invalidates the recovery receipt before any provider work', async () => {
  const f = fixture(original)
  f.state.saved = { ...original, path: '/elsewhere' }
  await expect(f.send()).rejects.toThrow('task changed')
  expect(f.calls).toEqual(['hydrateSession', 'recoverTaskWorkspace', 'hydrateSession'])
})

test('manual recovery distinguishes snapshot and locate, preserves context and waits for send', async () => {
  for (const choice of [restore, { entry: main, restore: false } as const]) {
    const f = fixture(choice.restore ? original : { kind: 'local' })
    await repairTaskWorkspace(f.client, f.task, '/repo', choice, () => true)
    expect(f.operations).toEqual([
      ...(choice.restore ? [] : [{ type: 'listWorktrees', cwd: '/repo', skip_status: true }]),
      {
        type: 'recoverTaskWorkspace',
        session_id: f.task.id,
        path: choice.restore ? null : main.path,
        restore: choice.restore,
      },
    ])
    expect(f.state.live.pending_provider_context).toStartWith(
      'prior\n\nThe task workspace has been recovered.',
    )
    expect(f.state.live.pending_provider_context).toContain(
      choice.restore ? '/original' : main.path,
    )
    expect(f.calls).not.toContain('promptWithConfiguration')
    expect(f.events).toEqual([false])
  }
})

test('manual recovery rejects concurrent use, navigation, project moves and stale tasks', async () => {
  const f = fixture(original)
  await withWorkspaceUse(f.task.id, async () => {
    await expect(f.repair()).rejects.toThrow('Wait')
  })
  await expect(
    repairTaskWorkspace(f.client, f.task, '/repo', restore, () => false),
  ).rejects.toThrow('selected task')
  await expect(
    repairTaskWorkspace(f.client, f.task, '/other', restore, () => true),
  ).rejects.toThrow('project changed')
  for (const patch of [
    { status: 'working' as const },
    { archived_at: 2 },
    { workspace: original },
    { history_generation: 42 },
  ]) {
    f.state.live = { ...f.task, ...patch }
    await expect(f.repair()).rejects.toThrow('checkout changed')
  }
  expect(f.operations).toEqual([])
})

test('a failed reminder save still refreshes the recovered checkout and prevents repeat restore', async () => {
  const f = fixture(original)
  f.state.failSave = true
  await expect(f.repair()).rejects.toBeInstanceOf(RecoveryNoticeError)
  expect(f.events).toEqual([false])
  await expect(f.repair()).rejects.toThrow('checkout changed')
  expect(f.operations).toHaveLength(1)
})

test('locate rejects a removed, ambiguous or replaced worktree before changing the task', async () => {
  for (const entries of [
    [],
    [main, main],
    [{ ...main, branch: null }],
    [{ ...main, head: 'new' }],
    [{ ...main, isMain: false }],
    [{ ...main, path: '/other' }],
  ]) {
    const f = fixture(original)
    f.state.entries = entries
    await expect(
      repairTaskWorkspace(f.client, f.task, '/repo', { entry: main, restore: false }, () => true),
    ).rejects.toThrow('worktree changed')
    expect(f.calls).toEqual(['loadTaskState', 'listWorktrees'])
    expect(f.state.watchers.size).toBe(0)
  }
})

test('reconnecting during manual repair invalidates the visit even if the client is back online', async () => {
  for (const stage of ['loadTaskState', 'hydrateSession', 'recoverTaskWorkspace']) {
    const f = fixture(original)
    f.state.interruptAt = stage
    await expect(f.repair()).rejects.toThrow('selected task')
    expect(f.operations).toHaveLength(stage === 'recoverTaskWorkspace' ? 1 : 0)
    expect(f.calls).not.toContain('saveTaskState')
    expect(f.state.watchers.size).toBe(0)
  }
})

test('a lost repair reply reconciles the saved checkout without replaying or writing context', async () => {
  const f = fixture(original)
  f.state.loseReply = true
  await expect(f.repair()).rejects.toBeInstanceOf(RecoveryNoticeError)
  expect(f.events).toEqual([false])
  expect(f.calls.at(-1)).toBe('hydrateSession')
  expect(f.calls).not.toContain('saveTaskState')
  await expect(f.repair()).rejects.toThrow('checkout changed')
  expect(f.operations).toHaveLength(1)
  const missing = fixture(null)
  missing.state.loseReply = true
  await expect(missing.repair()).rejects.toThrow('reply lost')
  expect(missing.events).toEqual([])
  expect(missing.operations).toHaveLength(1)
})

test('a changed worktree ownership or base stops resume before checkpoint capture', async () => {
  for (const change of [{ borrowed: true }, { baseBranch: 'other' }]) {
    const f = fixture(original)
    f.state.saved = { ...original, ...change }
    await expect(f.send()).rejects.toThrow('task changed')
    expect(f.operations).toHaveLength(1)
  }
})

test('manual recovery refreshes another client’s assignment without overwriting it', async () => {
  for (const workspace of [original, { kind: 'local' } as const]) {
    const f = fixture(null)
    f.state.live = { ...f.task, workspace }
    await expect(f.repair()).rejects.toBeInstanceOf(RecoveryNoticeError)
    expect(f.events).toEqual([false])
    expect(f.operations).toHaveLength(0)
    expect(f.calls).not.toContain('saveTaskState')
  }
  const transferred = fixture(null)
  transferred.state.live = { ...transferred.task, workspace: { ...original, adoptedBy: 'other' } }
  await expect(transferred.repair()).rejects.toThrow('checkout changed')
  expect(transferred.events).toEqual([])
})

test('a runtime assignment winning a snapshot race never receives a restore reminder', async () => {
  const f = fixture({ ...original, borrowed: true })
  await expect(f.repair()).rejects.toBeInstanceOf(RecoveryNoticeError)
  expect(f.events).toEqual([false])
  expect(f.operations).toHaveLength(1)
  expect(f.calls).not.toContain('saveTaskState')
})

test('confirmed manual recovery releases only the unchanged follow-up that needed repair', async () => {
  for (const mode of [
    'ready',
    'edited',
    'reordered',
    'stopped',
    'lost',
    'failed-save',
    'after-attach',
    'changed-root',
  ]) {
    const f = fixture(original)
    f.state.manualOnly = true
    const message = { id: 'next', content: 'review', durable: true }
    f.task.queued_messages = [message]
    const store = createFollowUpStore(
      () => {},
      async () => {
        if (mode === 'after-attach') f.state.live.queued_messages = [{ ...message, content: 'new' }]
        if (mode === 'changed-root') f.state.live.workspace = { ...original, path: '/other' }
      },
      async () => {},
    )
    store.setClient(f.client)
    await store.refresh(f.task.id)
    expect(store.errors[f.task.id]).toContain('needs to be recovered')
    expect(f.calls).not.toContain('promptWithConfiguration')
    if (mode === 'edited') f.state.live.queued_messages = [{ ...message, content: 'changed' }]
    if (mode === 'reordered') f.state.live.queued_messages = [{ ...message, id: 'other' }, message]
    if (mode === 'stopped') f.state.live.turns[0]!.status = 'interrupted'
    f.state.failSave = mode === 'failed-save'
    f.state.loseReply = mode === 'lost'
    if (f.state.failSave || f.state.loseReply)
      await expect(f.repair()).rejects.toBeInstanceOf(RecoveryNoticeError)
    else await f.repair()
    await Bun.sleep(0)
    expect(
      f.calls.filter((call) => call === 'promptWithConfiguration'),
      mode,
    ).toHaveLength(mode === 'ready' ? 1 : 0)
    if (mode === 'ready') {
      expect(f.calls.indexOf('saveTaskState')).toBeLessThan(f.calls.indexOf('attachSession'))
      expect(store.errors[f.task.id]).toBeUndefined()
      await store.refresh(f.task.id)
      expect(f.state.submissions).toEqual([
        expect.objectContaining({
          messageId: 'next',
          prompt: 'review',
          presentation: expect.objectContaining({ fromDurableQueue: true }),
        }),
      ])
      expect(store.queues[f.task.id]).toEqual([])
    }
    store.setClient(null)
  }
})

test('an echoed task ID cannot release a follow-up when the daemon rejected the reminder or changed the assignment', async () => {
  for (const echo of [
    { pending_provider_context: 'prior' },
    { detail_loaded: false },
    { workspace: { ...original, borrowed: true } },
    { history_generation: 9 },
    { status: 'working' as const },
  ]) {
    const f = fixture(original)
    f.state.echo = echo
    const receipts: unknown[] = []
    watchTaskRecovery(f.client, (event) => {
      if (event.repaired) receipts.push(event.repaired)
    })
    await expect(f.repair()).rejects.toBeInstanceOf(RecoveryNoticeError)
    expect(receipts).toEqual([])
    expect(f.events).toEqual([false])
    expect(f.operations).toHaveLength(1)
    expect(f.calls.filter((call) => call === 'saveTaskState')).toHaveLength(1)
  }
})

test('local checkout repair keeps the selected project path through queued dispatch', async () => {
  for (const stage of ['stable', 'repair', 'checkpoint', 'attach']) {
    const f = fixture({ kind: 'local' })
    f.state.manualOnly = true
    f.task.queued_messages = [{ id: 'next', content: 'review', durable: true }]
    const store = createFollowUpStore(
      () => {},
      async () => {
        if (stage === 'attach') f.state.projectPath = '/moved'
      },
      async () => {
        if (stage === 'checkpoint' && f.state.live.workspace?.kind === 'local')
          f.state.projectPath = '/moved'
      },
    )
    store.setClient(f.client)
    await store.refresh(f.task.id)
    f.state.moveDuringRepair = stage === 'repair'
    const repair = repairTaskWorkspace(
      f.client,
      f.task,
      '/repo',
      { entry: main, restore: false },
      () => true,
    )
    if (stage === 'repair') {
      await expect(repair).rejects.toBeInstanceOf(RecoveryNoticeError)
      expect(f.calls).not.toContain('saveTaskState')
    } else await repair
    await Bun.sleep(0)
    if (stage === 'checkpoint') expect(f.calls).not.toContain('captureTurnStart')
    expect(f.state.submissions, stage).toHaveLength(stage === 'stable' ? 1 : 0)
    store.setClient(null)
  }
})

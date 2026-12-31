import { existingCheckoutReply } from './existing-checkout.fixture'
import { expect, test } from 'bun:test'
import type { AgentSession, SessionWorkspace, WakuClient } from '@waku/client'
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
const restore = { path: null, restore: true } as const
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
  const state = { live: task, saved: workspace, failSave: false }
  const calls: string[] = []
  const events: boolean[] = []
  const operations: unknown[] = []
  const client = {
    connected: true,
    async request(command: Parameters<WakuClient['request']>[0]) {
      calls.push(command.type === 'workspace' ? command.operation.type : command.type)
      switch (command.type) {
        case 'loadTaskState':
          return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
        case 'hydrateSession':
          return { type: 'session', session: state.live }
        case 'workspace':
          operations.push(command.operation)
          const checkout = existingCheckoutReply(command)
          if (checkout) return checkout
          if (command.operation.type === 'recoverTaskWorkspace') {
            if (state.saved) state.live = { ...state.live, workspace: state.saved }
            return { type: 'workspace', result: { type: 'taskWorkspace', workspace } }
          }
          return { type: 'workspace', result: { type: 'ack' } }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'promptWithConfiguration':
          return { type: 'ack' }
        case 'saveTaskState':
          if (state.failSave) throw new Error('offline')
          state.live = command.sessions[0]!
          return { type: 'taskStateSaved', sessions: command.sessions }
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
  for (const choice of [restore, { path: '/repo', restore: false } as const]) {
    const f = fixture(choice.restore ? original : { kind: 'local' })
    await repairTaskWorkspace(f.client, f.task, '/repo', choice, () => true)
    expect(f.operations).toEqual([
      { type: 'recoverTaskWorkspace', session_id: f.task.id, ...choice },
    ])
    expect(f.state.live.pending_provider_context).toStartWith(
      'prior\n\nThe task workspace has been recovered.',
    )
    expect(f.state.live.pending_provider_context).toContain(choice.path ?? '/original')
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

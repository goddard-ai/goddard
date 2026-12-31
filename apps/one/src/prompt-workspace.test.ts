import { watchPromptWarnings } from './prompt-warning'
import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { sendPrompt } from './send-prompt'
import { watchTaskRecovery } from './task-workspace-recovery'

function fixture(path = '/repo') {
  const task: AgentSession = {
    ...newTask('p'),
    metadata_revision: 4,
    workspace:
      path === '/repo'
        ? {
            kind: 'worktree',
            path: '/wt',
            name: 'topic',
            branch: 'feature',
            baseBranch: 'dev',
            borrowed: true,
          }
        : { kind: 'local' },
  }
  const state = {
    task,
    created: true,
    archived: true,
    blocked: false,
    invalid: false,
    changed: false,
    checkpoint: 'ok',
  }
  const calls: string[] = []
  const operations: unknown[] = []
  const recreated: string[] = []
  const client = {
    connected: true,
    async request(command: Parameters<WakuClient['request']>[0]) {
      calls.push(command.type === 'workspace' ? command.operation.type : command.type)
      switch (command.type) {
        case 'hydrateSession':
          return { type: 'session', session: state.task }
        case 'loadTaskState':
          return {
            type: 'taskState',
            projects: [{ id: 'p', path }],
            projectlessRoot: '/home/.goddard/projects',
          }
        case 'workspace': {
          const op = command.operation
          operations.push(op)
          if (op.type === 'captureTurnStart') {
            if (state.checkpoint === 'failed') throw new Error('Disk full')
            if (state.checkpoint === 'invalid') return { type: 'ack' }
          }
          if (op.type === 'hasRef')
            return { type: 'workspace', result: { type: 'bool', value: state.archived } }
          if (op.type === 'ensureWorktree' && !state.invalid)
            return {
              type: 'workspace',
              result: { type: 'worktreeEnsured', created: state.created, branch: null },
            }
          if (op.type === 'restoreProjectlessWorkspace' && !state.invalid)
            return { type: 'workspace', result: { type: 'bool', value: state.created } }
          return { type: 'workspace', result: { type: 'ack' } }
        }
        case 'applySidebarIntent': {
          if (state.blocked)
            return {
              type: 'sidebarIntent',
              result: { type: 'blocked', reason: 'ownership changed' },
            }
          expect(command.intent).toMatchObject({
            expected_revision: 4,
            expected: { type: 'task', id: task.id, edit: { workspace: task.workspace } },
            edit: {
              type: 'task',
              id: task.id,
              edit: { workspace: { ...task.workspace, branch: null } },
            },
          })
          if (task.workspace?.kind !== 'worktree') throw new Error('wrong workspace')
          state.task = {
            ...task,
            metadata_revision: 5,
            workspace: { ...task.workspace, branch: null },
            status: state.changed ? 'working' : 'idle',
          }
          return { type: 'sidebarIntent', result: { type: 'task', session: state.task } }
        }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'promptWithConfiguration':
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  watchTaskRecovery(client, (event) => {
    if (event.recreated) recreated.push(event.id)
  })
  return {
    client,
    state,
    calls,
    operations,
    recreated,
    send: () => sendPrompt(client, task, 'continue', async () => {}),
  }
}

test('a vanished branch is repaired through the expected workspace before checkpoint and delivery', async () => {
  const f = fixture()
  await f.send()
  const archive = `refs/waku/session-${f.state.task.id}-archive`
  expect(f.operations).toEqual([
    { type: 'hasRef', cwd: '/repo', git_ref: archive },
    {
      type: 'ensureWorktree',
      project_path: '/repo',
      path: '/wt',
      branch: 'feature',
      base_ref: archive,
    },
    { type: 'deleteRef', cwd: '/repo', git_ref: archive },
    expect.objectContaining({ type: 'captureTurnStart', cwd: '/wt' }),
  ])
  expect(f.calls).toEqual([
    'hydrateSession',
    'loadTaskState',
    'hasRef',
    'ensureWorktree',
    'applySidebarIntent',
    'deleteRef',
    'hydrateSession',
    'attachSession',
    'captureTurnStart',
    'promptWithConfiguration',
  ])
  expect(f.recreated).toEqual([f.state.task.id])
})

test('an existing checkout drops a stale archive without changing its branch or reporting recreation', async () => {
  const f = fixture()
  f.state.created = false
  await f.send()
  expect(f.calls).toContain('deleteRef')
  expect(f.calls).not.toContain('applySidebarIntent')
  expect(f.recreated).toEqual([])
})

test('failed ensure, stale ownership and concurrent sends stop before attaching', async () => {
  for (const key of ['invalid', 'blocked', 'changed'] as const) {
    const f = fixture()
    f.state[key] = true
    await expect(f.send()).rejects.toThrow()
    if (key !== 'changed') expect(f.calls).not.toContain('deleteRef')
    expect(f.calls).not.toContain('attachSession')
    expect(f.calls).not.toContain('captureTurnStart')
    expect(f.calls).not.toContain('promptWithConfiguration')
  }
})

test('restore a projectless directory on its host before attachment, excluding the legacy home', async () => {
  for (const created of [false, true]) {
    const path = '/home/.goddard/projects/chat'
    const f = fixture(path)
    f.state.created = created
    await f.send()
    expect(f.operations[0]).toEqual({ type: 'restoreProjectlessWorkspace', path })
    expect(f.calls.indexOf('restoreProjectlessWorkspace')).toBeLessThan(
      f.calls.indexOf('attachSession'),
    )
  }
  const legacy = fixture('/home/.goddard')
  await legacy.send()
  expect(legacy.calls).not.toContain('restoreProjectlessWorkspace')
  const missing = fixture('/home/.goddard/projects/chat')
  missing.state.invalid = true
  await expect(missing.send()).rejects.toThrow('Could not restore')
  expect(missing.calls).not.toContain('attachSession')
})

test('temporary chat sends without creating a Git snapshot', async () => {
  const f = fixture('/local')
  f.state.task.incognito = true
  await f.send()
  expect(f.calls).not.toContain('captureTurnStart')
  expect(f.calls).toContain('promptWithConfiguration')
})

test('checkpoint failures warn only the originating client and leave delivery enabled', async () => {
  for (const checkpoint of ['failed', 'invalid', 'ok']) {
    const f = fixture('/local')
    f.state.checkpoint = checkpoint
    const warnings: unknown[] = []
    const stop = watchPromptWarnings(f.client, (id, warning) => warnings.push({ id, warning }))
    const other = watchPromptWarnings(fixture().client, () => warnings.push('other'))
    await f.send()
    expect(warnings).toEqual(
      checkpoint === 'ok'
        ? []
        : [
            {
              id: f.state.task.id,
              warning: {
                key: 'errors.capture_pre_turn_checkpoint',
                error:
                  checkpoint === 'failed'
                    ? 'Disk full'
                    : 'The daemon returned an invalid workspace response.',
              },
            },
          ],
    )
    expect(f.calls.filter((call) => call === 'promptWithConfiguration')).toHaveLength(1)
    stop()
    other()
  }
})

test('a retained tail uses the same absolute turn numbers for checkout recovery and the next snapshot', async () => {
  const f = fixture()
  f.state.archived = false
  f.state.created = false
  f.state.task.turns = [
    {
      id: 'turn',
      turn_count: 42,
      status: 'completed',
      provider_turn_started: true,
      started_at: 1,
      completed_at: 2,
      checkpoint: null,
    },
  ]
  await f.send()
  expect(f.operations[1]).toMatchObject({
    type: 'ensureWorktree',
    base_ref: `refs/waku/session-${f.state.task.id}-turn-42`,
  })
  expect(f.operations[2]).toMatchObject({ type: 'captureTurnStart', turn_count: 43 })
})

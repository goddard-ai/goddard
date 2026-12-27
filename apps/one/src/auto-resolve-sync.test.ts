import { expect, test } from 'bun:test'
import { readComposerPreferences, type AgentSession, type WakuClient } from '@waku/client'
import { automaticResolution, startSyncResolution, type ResolutionTask } from './auto-resolve-sync'
import { pickerConflict } from './palette-sync'
import { claimRemoteGitOwner } from './remote-git-owner'
import { pendingGitOperation } from './git-operation'

function fixture(kind: 'merge' | 'rebase' = 'rebase', remote = false) {
  const data = new Map<string, string>()
  const storage = {
    get length() {
      return data.size
    },
    key: (i: number) => Array.from(data.keys())[i] ?? null,
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => data.set(k, v),
    removeItem: (k: string) => data.delete(k),
  } as unknown as Storage
  const daemon = remote ? 'remote' : 'local'
  const checkout = JSON.stringify([daemon, '/base'])
  const key = 'goddard.one.pending-sync:' + checkout
  if (remote) expect(claimRemoteGitOwner(storage, checkout, 'ssh')).toBe('ready')
  const record = JSON.stringify({
    attempt: 'attempt',
    target: { branch: 'main', upstream: 'origin/main' },
    picker: '/task',
    conflict: { in_progress: kind, files: ['file'] },
    stoppedHead: kind === 'rebase' ? 'detached' : undefined,
  })
  storage.setItem(key, record)
  const calls: string[] = []
  const prompts: any[] = []
  const state = {
    current: true,
    head: 'detached',
    path: '/base',
    loseAck: false,
    afterSave: () => {},
    disconnect: () => {},
  }
  let saved: AgentSession | undefined
  let resolution: ResolutionTask | undefined
  const client = {
    connected: true,
    subscribeConnectionState(fn: (state: string) => void) {
      state.disconnect = () => fn('disconnected')
      return () => {}
    },
    async request(command: any, taskId?: string) {
      calls.push(command.operation?.type ?? command.type)
      switch (command.type) {
        case 'workspace':
          expect(command.operation.cwd).toBe('/base')
          if (command.operation.type === 'inspectBranchMetadata')
            return {
              type: 'workspace',
              result: {
                type: 'branchMetadata',
                snapshot: {
                  current: kind === 'merge' ? 'main' : null,
                  detached_head: kind === 'merge' ? null : state.head,
                },
              },
            }
          return { type: 'workspace', result: { type: 'ack' } }
        case 'loadTaskState':
          return {
            type: 'taskState',
            projects: [{ id: 'base-project', path: state.path }],
            sessions: [],
          }
        case 'saveTaskState':
          saved = command.sessions[0]
          state.afterSave()
          return { type: 'taskStateSaved', sessions: [saved] }
        case 'hydrateSession':
          return { type: 'session', session: saved }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'promptWithConfiguration':
          prompts.push({ ...command, taskId })
          if (state.loseAck) throw new Error('offline')
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const scope = {
    client,
    daemon,
    cwd: '/task',
    current: () => state.current,
    remoteOwner: remote ? 'ssh' : undefined,
  }
  const recovery = pickerConflict(scope, '/base', storage)!
  const prefs = { ...readComposerPreferences(null, daemon), lastModel: 'chosen' }
  return {
    state,
    calls,
    prompts,
    checkout,
    task: () => resolution?.task,
    pending: () => storage.getItem(key),
    run: () =>
      startSyncResolution(recovery, storage, prefs, (value) => {
        resolution = value
      }),
  }
}

test('automatic sync resolution is opt-in and never triggered by a restored journal', () => {
  expect(automaticResolution(false, 'new')).toBeFalse()
  expect(automaticResolution(true, 'saved')).toBeFalse()
  expect(automaticResolution(true, 'new')).toBeTrue()
})

for (const kind of ['merge', 'rebase'] as const)
  test('starts one fresh checkout-local task for ' + kind, async () => {
    const f = fixture(kind, kind === 'merge')
    await f.run()
    const task = f.task()!
    expect(task).toMatchObject({
      project_id: 'base-project',
      workspace: { kind: 'local' },
      model: 'chosen',
    })
    expect(f.prompts).toHaveLength(1)
    expect(f.prompts[0]).toMatchObject({
      taskId: task.id,
      messageId: task.messages[0]!.id,
      turnId: task.turns[0]!.id,
      attachments: [],
    })
    expect(f.prompts[0].prompt).toBe(task.messages[0]!.content)
    expect(f.prompts[0].prompt).toContain(
      kind === 'merge' ? 'complete the merge' : 'continue the rebase',
    )
    expect(f.pending()).toBeNull()
    await expect(f.run()).rejects.toThrow('changed')
    expect(f.prompts).toHaveLength(1)
  })

test('a stale conflict cannot create a task or reuse a project draft', async () => {
  const f = fixture()
  f.state.head = 'changed'
  await expect(f.run()).rejects.toThrow('no longer matches')
  expect(f.calls).toEqual(['inspectBranchMetadata'])
  expect(f.pending()).not.toBeNull()
})

test('rechecks checkout, navigation, connection and stopped HEAD before sending', async () => {
  for (const change of ['project', 'selection', 'disconnect', 'head']) {
    const f = fixture()
    f.state.afterSave = () => {
      if (change === 'project') f.state.path = '/other'
      if (change === 'selection') f.state.current = false
      if (change === 'disconnect') f.state.disconnect()
      if (change === 'head') f.state.head = 'other'
    }
    await expect(f.run()).rejects.toThrow()
    expect(f.prompts).toHaveLength(0)
    expect(f.pending()).not.toBeNull()
    expect(pendingGitOperation(f.checkout)).toBeUndefined()
  }
})

test('a lost acknowledgement retains the recovery record and saved task without resending', async () => {
  const f = fixture()
  f.state.loseAck = true
  await expect(f.run()).rejects.toThrow('may have been accepted')
  expect(f.task()?.id).toBe(f.prompts[0].taskId)
  expect(f.prompts).toHaveLength(1)
  expect(f.pending()).not.toBeNull()
  expect(pendingGitOperation(f.checkout)).toBeUndefined()
})
